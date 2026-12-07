import {bundle} from "@remotion/bundler";
import {build} from "esbuild";
import {resolve} from "node:path";

const [project, engine] = process.argv.slice(2);
if (engine === "remotion") {
  await bundle({entryPoint: resolve(project, "remotion.mjs"), outDir: resolve(project, "bundle"),
    publicDir: resolve(project, "public"), onProgress: () => {}});
} else {
  await build({entryPoints: [resolve(project, "hyperframes.mjs")],
    bundle: true, minify: true, outfile: resolve(project, "public", "draw.js")});
}
