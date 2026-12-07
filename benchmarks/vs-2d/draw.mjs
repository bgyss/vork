import React from "react";

const h = React.createElement;
const propNames = {
  stroke: "stroke",
  "fill-rule": "fillRule", "fill-opacity": "fillOpacity", "stroke-width": "strokeWidth",
  "stroke-linecap": "strokeLinecap", "stroke-linejoin": "strokeLinejoin",
  "stroke-miterlimit": "strokeMiterlimit", "stroke-dasharray": "strokeDasharray",
  "stroke-dashoffset": "strokeDashoffset", "stroke-opacity": "strokeOpacity",
};

export function seconds(value) {
  if (typeof value === "number") return value;
  const [num, den = 1] = value.split("/").map(Number);
  return num / den;
}

function mix(a, b, t) {
  return Array.isArray(a) ? a.map((value, i) => mix(value, b[i], t)) : a + (b - a) * t;
}

const numberPattern = /[-+]?(?:\d*\.\d+|\d+\.?\d*)(?:e[-+]?\d+)?/gi;
function sample(track, time) {
  const {keys, interpolation} = track;
  let lo = 0, hi = keys.length;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    if (seconds(keys[mid][0]) <= time + 1e-9) lo = mid;
    else hi = mid;
  }
  const [start, a] = keys[lo];
  if (hi === keys.length || seconds(start) >= time - 1e-9 || interpolation === "STEP") return a;
  const [end, b] = keys[hi];
  let t = (time - seconds(start)) / (seconds(end) - seconds(start));
  if (interpolation === "CUBICSPLINE") t = t * t * (3 - 2 * t);
  if (typeof a === "number" || (Array.isArray(a) && typeof a[0] === "number")) return mix(a, b, t);
  if (track.path.at(-1) === "d" && a.replace(numberPattern, "") === b.replace(numberPattern, "")) {
    const next = b.match(numberPattern).map(Number);
    let index = 0;
    return a.replace(numberPattern, (value) => mix(Number(value), next[index++], t));
  }
  return a;
}

export function compile(scene, asset, video) {
  const global = new Map();
  for (const animation of scene.animation ?? []) {
    for (const track of animation.tracks) {
      if (track.path[0] === "nodes") {
        const name = track.path.at(-2);
        if (!global.has(name)) global.set(name, []);
        global.get(name).push(track);
      }
    }
  }
  const masks = new Set();
  const scan = (nodes) => {
    for (const node of nodes) {
      for (const field of ["clip-path", "mask"]) if (node[field]) masks.add(node[field]);
      scan(node.children ?? []);
    }
  };
  scan(scene.nodes);
  const definitions = new Map();
  const definitionNodes = [];

  function build(node, id) {
    const tracks = [...(global.get(node.name) ?? []),
      ...(node.animation ?? []).flatMap(({tracks}) => tracks)];
    const children = (node.children ?? []).map((child, i) => build(child, `${id}-${i}`));

    const drawNode = (time, asDefinition = false) => {
      if (masks.has(node.name) && !asDefinition) return null;
      const [start, end] = Array.isArray(node.active) ? node.active : [null, null];
      if (node.active === false || (start !== null &&
        (time < seconds(start) - 1e-9 || time >= seconds(end) - 1e-9))) return null;
      const localTime = (time - seconds(node.time?.start ?? start ?? 0)) *
        seconds(node.time?.speed ?? 1) + seconds(node.time?.offset ?? 0);
      const fields = tracks.length ? {...node} : node;
      for (const track of tracks) {
        const field = track.path.at(-1);
        fields[field] = sample(track, track.path.length === 1 ? localTime : time);
      }
      if (fields.visible === false) return null;
      const [x, y] = fields.translation ?? [0, 0];
      const [sx, sy] = fields.scale ?? [1, 1];
      const rot = fields.rotation;
      const angle = rot?.euler ? rot.euler[2] * 180 / Math.PI :
        Array.isArray(rot) && rot.length === 4 ? 2 * Math.atan2(rot[2], rot[3]) * 180 / Math.PI : 0;
      const props = {
        key: id, transform: `translate(${x} ${y}) rotate(${angle}) scale(${sx} ${sy})`,
        opacity: fields.opacity,
        clipPath: fields["clip-path"] && `url(#clip-${definitions.get(fields["clip-path"])})`,
        mask: fields.mask && `url(#mask-${definitions.get(fields.mask)})`,
        style: fields.filter ? {filter: fields.filter} : undefined,
      };
      if (asDefinition) return h("path", {d: fields.d, transform: props.transform, fill: fields.fill ?? "#fff"});
      const paint = Object.fromEntries(Object.entries(propNames).map(([key, attr]) => [attr, fields[key]]));
      paint.strokeDasharray = Array.isArray(paint.strokeDasharray)
        ? paint.strokeDasharray.join(" ") : paint.strokeDasharray;
      const fill = fields.fill ?? "#000";
      paint.fill = fill;
      if (fields.type === "text") {
        const size = fields["font-size"] ?? 16;
        const align = fields["text-align"];
        const anchor = align === "center" ? "middle" : align === "right" ? "end" : "start";
        const width = fields.width ?? 0;
        const fonts = [fields.font].flat().map((name) => scene.benchFonts[name]);
        const family = [...fonts.flatMap((font) => font?.family ?? []), "sans-serif"].join(",");
        const baseline = fonts[0]?.ascent ?? 0.82;
        const lineHeight = (fields["line-height"] ?? 1.2) * size;
        const x = anchor === "middle" ? width / 2 : anchor === "end" ? width : 0;
        const content = fields.content ?? "";
        const lines = Array.isArray(content)
          ? [content.map((run, i) => h("tspan", {
            key: i, fill: run.fill, fontSize: run["font-size"],
            fontFamily: run.font ? [run.font].flat().map((font) => scene.benchFonts[font]?.family).join(",") : undefined,
            fontStyle: run["font-style"], fontWeight: run["font-weight"],
            letterSpacing: run["letter-spacing"],
          }, run.content))]
          : content.split("\n");
        return h("text", {...props, ...paint, fontFamily: family, fontSize: size,
          fontWeight: fields["font-weight"], textAnchor: anchor, xmlSpace: "preserve",
          letterSpacing: fields["letter-spacing"], fontStyle: fields["font-style"],
          style: {...props.style, fontFeatureSettings: fields["font-feature-settings"],
            fontVariationSettings: fields["font-variation-settings"]}},
        lines.map((line, i) => h("tspan", {key: i, x, y: baseline * size + i * lineHeight}, line)));
      }
      if (fields.type === "path") {
        if (typeof fill === "object") {
          const image = scene.images[fill.image];
          const [ix, iy, width, height] = scene.benchImageBounds[id];
          const idClip = `media-${id}`;
          const file = asset(image.file);
          const media = /\.mp4$/i.test(file) && video
            ? h("foreignObject", {x: ix, y: iy, width, height},
              video({src: file, id, width, height, duration: seconds(scene.render.duration)}))
            : h("image", {x: ix, y: iy, width, height, href: file,
              preserveAspectRatio: fill.fit === "fill" ? "none" :
                fill.fit === "contain" ? "xMidYMid meet" : "xMidYMid slice"});
          return h("g", props, h("clipPath", {id: idClip}, h("path", {d: fields.d})),
            h("g", {clipPath: `url(#${idClip})`}, media));
        }
        const gradients = [];
        for (const kind of ["fill", "stroke"]) {
          const gradient = scene.benchGradients[paint[kind]];
          if (gradient) {
            const gradientId = `gradient-${id}-${kind}`;
            paint[kind] = `url(#${gradientId})`;
            gradients.push(h("linearGradient", {key: kind, id: gradientId, ...gradient.direction},
              gradient.colors.map((color, i) => h("stop", {
                key: i, offset: i / (gradient.colors.length - 1), stopColor: color,
              }))));
          }
        }
        const pathProps = {...paint, d: fields.d, pathLength: fields.pathLength};
        return gradients.length
          ? h("g", props, h("defs", null, gradients), h("path", pathProps))
          : h("path", {...props, ...pathProps});
      }
      return h("g", props, children.map((child) => child(localTime)));
    };
    if (masks.has(node.name)) {
      definitions.set(node.name, id);
      definitionNodes.push([id, drawNode]);
    }
    return drawNode;
  }

  const roots = scene.nodes.map((node, i) => build(node, String(i)));
  const viewBox = scene.composition.viewBox ?? [0, 0, ...scene.render.resolution];
  return (frame) => {
    const time = frame / scene.render.fps;
    const defs = definitionNodes.flatMap(([id, drawNode]) => [
      h("clipPath", {key: `clip-${id}`, id: `clip-${id}`}, drawNode(time, true)),
      h("mask", {key: `mask-${id}`, id: `mask-${id}`}, drawNode(time, true)),
    ]);
    return h("svg", {viewBox: viewBox.join(" "), width: "100%", height: "100%",
      xmlns: "http://www.w3.org/2000/svg", style: {display: "block", background: scene.render.background}},
    h("defs", null, defs), roots.map((root) => root(time)));
  };
}

export function fontCss(scene, asset) {
  return Object.values(scene.benchFonts).map(({family, file}) =>
    `@font-face{font-family:${family};src:url(${JSON.stringify(asset(file))})}`).join("\n");
}
