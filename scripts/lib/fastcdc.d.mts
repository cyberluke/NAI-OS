export const FASTCDC_SCHEMA: string;
export const FASTCDC_ALGO: string;
export const MIN_CHUNK: number;
export const AVG_CHUNK: number;
export const MAX_CHUNK: number;
export const MASK_S: number;
export const MASK_L: number;
export const GEAR_TABLE: Uint32Array;

export interface ChunkEntry {
  offset: number;
  size: number;
  sha256: string;
}

export interface ChunkManifest {
  schema: string;
  algorithm: string;
  minChunk: number;
  avgChunk: number;
  maxChunk: number;
  totalSize: number;
  sha256: string;
  chunks: ChunkEntry[];
}

export function nextChunkLength(buf: Uint8Array, offset: number, end: number): number;
export function buildChunkManifestFromFile(filePath: string): ChunkManifest;
