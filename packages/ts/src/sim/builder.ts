import type { Scene } from '../schema.js';
import type { BuildResult } from '../assembly.js';
import { stdCommand } from '../lib/cli.js';
import type { RigidOptions, RigidResult, SoftOptions, SmokeOptions } from './contract.js';

export function build(builder: 'rigid', scene: Scene, options: RigidOptions): RigidResult;
export function build(builder: 'smoke', scene: Scene, options: SmokeOptions): BuildResult;
export function build(builder: 'soft', scene: Scene, options: SoftOptions): BuildResult;
export function build(...[builder, scene, options]:
  | ['rigid', Scene, RigidOptions]
  | ['smoke', Scene, SmokeOptions]
  | ['soft', Scene, SoftOptions]
): BuildResult | RigidResult {
  const wire = 'body' in options && typeof options.body !== 'string'
    ? { ...options, body: options.body.map(({angularVelocity, ...body}) => ({...body, angular_velocity: angularVelocity})) }
    : builder === 'smoke' ? smokeWire(options) : options;
  const response = stdCommand(builder, {scene, options: wire}, 'sim', ['--inline']) as {scene: Scene; result: BuildResult};
  Object.assign(scene, response.scene);
  return response.result;
}

function smokeWire({ coolingRate, burnRate, ...rest }: SmokeOptions) {
  return { ...rest, cooling_rate: coolingRate, burn_rate: burnRate };
}
