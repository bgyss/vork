import type { Clock } from '../schema.js';

type Vector = [number, number, number];
export const GRID_NAMES = ['density', 'temperature', 'fuel', 'velocity', 'flame'] as const;
export interface Domain { origin: Vector; size: Vector; resolution: Vector }
export interface SmokeProgram { program: string }
export type SmokeSource = { rate: Vector } | SmokeProgram;
export interface SmokeOptions {
  name: string;
  dt?: Clock;
  seed?: number;
  domain?: Domain;
  source?: SmokeSource | SmokeSource[];
  modifier?: SmokeProgram;
  force?: SmokeProgram;
  radius?: number;
  coolingRate?: number;
  burnRate?: number;
  soot_yield?: number;
  expansion?: number;
  boundary?: 'closed' | 'open';
  collider?: string[];
  turbulence?: number;
  buoyancy?: number;
  extinction?: number;
  emission?: Vector;
}

export interface RigidBox { type: 'box'; size: Vector }
export interface RigidSphere { type: 'sphere'; radius: number }
export interface RigidConvexHull { type: 'convex_hull'; vertices: Vector[] }
export interface RigidTriangleMesh { type: 'triangle_mesh' }
export type RigidShape = RigidBox | RigidSphere | RigidConvexHull;
export interface RigidBody {
  geometry: string;
  shape: RigidShape;
  materials?: string[];
  translation?: Vector;
  rotation?: [number, number, number, number];
  velocity?: Vector;
  angularVelocity?: Vector;
  mass?: number;
  friction?: number;
  bounciness?: number;
}
export interface RigidCollider {
  node: string;
  shape: RigidShape | RigidTriangleMesh;
  friction?: number;
  bounciness?: number;
}
export interface RigidForce { program: string; inputs?: Record<string, unknown> }
export interface RigidOptions {
  name: string;
  body: RigidBody[];
  collider?: RigidCollider[];
  dt?: Clock;
  seed?: number;
  gravity?: Vector;
  sleep?: boolean;
  force?: RigidForce;
}

export interface PieceGroup {
  geometry: string;
  node: string;
  id: number[];
}
export interface RigidResources {
  nodes: string[];
  programs: string[];
  materials: string[];
  buffers: string[];
  pieces: PieceGroup[];
}
export interface RigidResult {
  added: RigidResources;
}

export interface SoftOptions { name: string; body: string; collider?: string }
