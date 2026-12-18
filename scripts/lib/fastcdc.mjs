// Copyright (c) NAI OS / NANOTRIK.AI
// Licensed under the MIT License.
//
// Deterministic Content-Defined Chunking (`fastcdc-gear-v1`) shared byte-for-byte
// with NAI OS (Rust) and NAI Setup Center (C#).
//
// Parameters:
//   MIN_CHUNK = 262_144   (256 KiB)
//   AVG_CHUNK = 1_048_576 (1 MiB)
//   MAX_CHUNK = 4_194_304 (4 MiB)
//   MASK_S    = 0x0007ffe0 (11 bits below 1 MiB)
//   MASK_L    = 0x0001ff80 (9 bits above 1 MiB)
//   SEED      = 0x4e414931 ("NAI1" SplitMix32)

import { createHash } from "node:crypto";
import fs from "node:fs";

export const FASTCDC_SCHEMA = "nai.cas.chunks.v1";
export const FASTCDC_ALGO = "fastcdc-gear-v1";
export const MIN_CHUNK = 262_144;
export const AVG_CHUNK = 1_048_576;
export const MAX_CHUNK = 4_194_304;
export const MASK_S = 0x0007_ffe0;
export const MASK_L = 0x0001_ff80;

export const GEAR_TABLE = (() => {
  const table = new Uint32Array(256);
  let state = 0x4e41_4931 >>> 0;
  for (let i = 0; i < 256; i++) {
    state = (state + 0x9e37_79b9) >>> 0;
    let z = state;
    z = Math.imul(z ^ (z >>> 16), 0x85eb_ca6b) >>> 0;
    z = Math.imul(z ^ (z >>> 13), 0xc2b2_ae35) >>> 0;
    z = (z ^ (z >>> 16)) >>> 0;
    table[i] = z;
  }
  return table;
})();

/**
 * Returns the length of the next FastCDC chunk in `buf[offset .. length]`,
 * where `length - offset` is either the remaining file size or >= MAX_CHUNK.
 * @param {Uint8Array} buf
 * @param {number} offset
 * @param {number} end
 */
export function nextChunkLength(buf, offset, end) {
  const n = end - offset;
  if (n <= MIN_CHUNK) {
    return n;
  }
  const max = n < MAX_CHUNK ? n : MAX_CHUNK;
  const mid = max < AVG_CHUNK ? max : AVG_CHUNK;
  let fp = 0;

  const warmStart = MIN_CHUNK - 32;
  for (let i = warmStart; i < MIN_CHUNK; i++) {
    fp = (((fp << 1) >>> 0) + GEAR_TABLE[buf[offset + i]]) >>> 0;
  }
  for (let i = MIN_CHUNK; i < mid; i++) {
    fp = (((fp << 1) >>> 0) + GEAR_TABLE[buf[offset + i]]) >>> 0;
    if ((fp & MASK_S) === 0) {
      return i + 1;
    }
  }
  for (let i = mid; i < max; i++) {
    fp = (((fp << 1) >>> 0) + GEAR_TABLE[buf[offset + i]]) >>> 0;
    if ((fp & MASK_L) === 0) {
      return i + 1;
    }
  }
  return max;
}

/**
 * Streams a file on disk in bounded 8 MiB windows and produces a deterministic
 * `nai.cas.chunks.v1` manifest without loading multi-GB files into RAM.
 * @param {string} filePath
 */
export function buildChunkManifestFromFile(filePath) {
  const stat = fs.statSync(filePath);
  const totalSize = stat.size;
  const fd = fs.openSync(filePath, "r");
  const fullHasher = createHash("sha256");
  const chunks = [];

  const WINDOW_CAP = MAX_CHUNK * 2; // 8 MiB sliding buffer
  const windowBuf = Buffer.allocUnsafe(WINDOW_CAP);
  let validLen = 0;
  let filePos = 0;
  let globalOffset = 0;

  try {
    while (globalOffset < totalSize) {
      // Refill window so at least MAX_CHUNK bytes are available (or EOF reached)
      while (validLen < MAX_CHUNK && filePos < totalSize) {
        const toRead = Math.min(WINDOW_CAP - validLen, totalSize - filePos);
        const bytesRead = fs.readSync(fd, windowBuf, validLen, toRead, filePos);
        if (bytesRead <= 0) break;
        validLen += bytesRead;
        filePos += bytesRead;
      }

      if (validLen === 0) {
        break;
      }

      const cutLen = nextChunkLength(windowBuf, 0, validLen);
      const slice = windowBuf.subarray(0, cutLen);
      fullHasher.update(slice);
      const chunkSha = createHash("sha256").update(slice).digest("hex");

      chunks.push({
        offset: globalOffset,
        size: cutLen,
        sha256: chunkSha,
      });

      globalOffset += cutLen;
      if (cutLen < validLen) {
        windowBuf.copyWithin(0, cutLen, validLen);
      }
      validLen -= cutLen;
    }
  } finally {
    fs.closeSync(fd);
  }

  return {
    schema: FASTCDC_SCHEMA,
    algorithm: FASTCDC_ALGO,
    minChunk: MIN_CHUNK,
    avgChunk: AVG_CHUNK,
    maxChunk: MAX_CHUNK,
    totalSize,
    sha256: fullHasher.digest("hex"),
    chunks,
  };
}
