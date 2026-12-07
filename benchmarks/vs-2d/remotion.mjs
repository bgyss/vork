import React from "react";
import {AbsoluteFill, Composition, OffthreadVideo, registerRoot, staticFile, useCurrentFrame}
  from "remotion";
import {compile, fontCss, seconds} from "./draw.mjs";
import scene from "./scene.json";

const h = React.createElement;
const draw = compile(scene, staticFile, ({src}) => h(OffthreadVideo, {
  src, muted: true, style: {width: "100%", height: "100%", objectFit: "cover"},
}));
function Frame() {
  return h(AbsoluteFill, null, h("style", null, fontCss(scene, staticFile)), draw(useCurrentFrame()));
}
function Root() {
  return h(Composition, {id: "Export", component: Frame, fps: scene.render.fps,
    width: scene.render.resolution[0], height: scene.render.resolution[1],
    durationInFrames: Math.round(seconds(scene.render.duration) * scene.render.fps)});
}
registerRoot(Root);
