import React from "react";
import {flushSync} from "react-dom";
import {createRoot} from "react-dom/client";
import {gsap} from "gsap";
import {compile, fontCss, seconds} from "./draw.mjs";
import scene from "./scene.json";

const root = createRoot(document.querySelector("#drawing"));
const clock = {time: 0};
const asset = (path) => `./${path}`;
// Video tiles are native HyperFrames clips in index.html so extraction can see them.
const draw = compile(scene, asset, () => null);
function frame() {
  flushSync(() => root.render(React.createElement(React.Fragment, null,
    React.createElement("style", null, fontCss(scene, asset)),
    draw(Math.floor(clock.time * scene.render.fps + 1e-4)))));
}
frame();
const timeline = gsap.timeline({paused: true});
timeline.to(clock, {time: seconds(scene.render.duration), duration: seconds(scene.render.duration),
  ease: "none", onUpdate: frame});
window.__timelines ??= {};
window.__timelines.export = timeline;
