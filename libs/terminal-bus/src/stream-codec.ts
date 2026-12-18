import type { PixelFormat, StreamEncoding } from "./types.ts";

/** Binary `StreamSeat` frame magic (`'NSTM'`). */
export const STREAM_FRAME_MAGIC = 0x4E53544D;
/** Current binary `StreamSeat` wire header version. */
export const STREAM_FRAME_VERSION = 1;
/** Serialized byte length of `StreamFrameHeader`. */
export const STREAM_FRAME_HEADER_SIZE = 32;
/** Serialized byte length of `DirtyRectHeader`. */
export const DIRTY_RECT_HEADER_SIZE = 16;
/** Serialized byte length of `CopyRectOp`. */
export const COPY_RECT_OP_SIZE = 12;

export const DIRTY_RECT_FLAG_KEYFRAME = 0x01;
export const DIRTY_RECT_FLAG_XOR_DELTA = 0x02;

/** Wire `u8` discriminants matching `nai_desk_abi::stream::PixelFormat` and `naf_lite.h`. */
export enum PixelFormatCode {
  Bgra32 = 0,
  Bgr24 = 1,
  Rgb565 = 2,
  Pal8Vga = 3,
  I420 = 4,
}

/** Wire `u8` discriminants matching `nai_desk_abi::stream::StreamEncoding` and `naf_lite.h`. */
export enum StreamEncodingCode {
  ShmLease = 0,
  CopyRect = 1,
  XorLz4 = 2,
  Zrle = 3,
  Mjpeg = 4,
  Xvid = 5,
  WebRtc = 6,
}

/** Wire `u8` discriminants matching `nai_desk_abi::stream::SeatLeaseMode` and `naf_lite.h`. */
export enum SeatLeaseModeCode {
  OperatorOverride = 0,
  AiAutonomous = 1,
  Paused = 2,
}

export interface StreamFrameHeader {
  magic: number;
  version: number;
  pixelFormat: PixelFormatCode;
  encoding: StreamEncodingCode;
  surfaceHash: bigint;
  seq: bigint;
  width: number;
  height: number;
  stride: number;
  tileCount: number;
}

export interface StreamFrameHeaderInput {
  magic?: number;
  version?: number;
  pixelFormat: PixelFormatCode | PixelFormat;
  encoding: StreamEncodingCode | StreamEncoding;
  surfaceHash: bigint;
  seq: bigint;
  width: number;
  height: number;
  stride: number;
  tileCount: number;
}

export interface DirtyRectHeader {
  x: number;
  y: number;
  width: number;
  height: number;
  encoding: StreamEncodingCode;
  flags: number;
  reserved: number;
  payloadLen: number;
}

export interface DirtyRectHeaderInput {
  x: number;
  y: number;
  width: number;
  height: number;
  encoding: StreamEncodingCode | StreamEncoding;
  flags?: number;
  reserved?: number;
  payloadLen: number;
}

export interface CopyRectOp {
  srcX: number;
  srcY: number;
  dstX: number;
  dstY: number;
  width: number;
  height: number;
}

export function pixelFormatToCode(format: PixelFormatCode | PixelFormat): PixelFormatCode {
  if (typeof format === "number") {
    return codeToPixelFormatCode(format);
  }
  switch (format) {
    case "BGRA32":
      return PixelFormatCode.Bgra32;
    case "BGR24":
      return PixelFormatCode.Bgr24;
    case "RGB565":
      return PixelFormatCode.Rgb565;
    case "PAL8_VGA":
      return PixelFormatCode.Pal8Vga;
    case "I420":
      return PixelFormatCode.I420;
  }
}

export function codeToPixelFormat(code: PixelFormatCode | number): PixelFormat {
  switch (codeToPixelFormatCode(code)) {
    case PixelFormatCode.Bgra32:
      return "BGRA32";
    case PixelFormatCode.Bgr24:
      return "BGR24";
    case PixelFormatCode.Rgb565:
      return "RGB565";
    case PixelFormatCode.Pal8Vga:
      return "PAL8_VGA";
    case PixelFormatCode.I420:
      return "I420";
  }
}

export function streamEncodingToCode(
  encoding: StreamEncodingCode | StreamEncoding,
): StreamEncodingCode {
  if (typeof encoding === "number") {
    return codeToStreamEncodingCode(encoding);
  }
  switch (encoding) {
    case "SHM_LEASE":
      return StreamEncodingCode.ShmLease;
    case "COPYRECT":
      return StreamEncodingCode.CopyRect;
    case "XOR_LZ4":
      return StreamEncodingCode.XorLz4;
    case "ZRLE":
      return StreamEncodingCode.Zrle;
    case "MJPEG":
      return StreamEncodingCode.Mjpeg;
    case "XVID":
      return StreamEncodingCode.Xvid;
    case "WEBRTC":
      return StreamEncodingCode.WebRtc;
  }
}

export function codeToStreamEncoding(code: StreamEncodingCode | number): StreamEncoding {
  switch (codeToStreamEncodingCode(code)) {
    case StreamEncodingCode.ShmLease:
      return "SHM_LEASE";
    case StreamEncodingCode.CopyRect:
      return "COPYRECT";
    case StreamEncodingCode.XorLz4:
      return "XOR_LZ4";
    case StreamEncodingCode.Zrle:
      return "ZRLE";
    case StreamEncodingCode.Mjpeg:
      return "MJPEG";
    case StreamEncodingCode.Xvid:
      return "XVID";
    case StreamEncodingCode.WebRtc:
      return "WEBRTC";
  }
}

function codeToPixelFormatCode(code: number): PixelFormatCode {
  if (code >= PixelFormatCode.Bgra32 && code <= PixelFormatCode.I420 && Number.isInteger(code)) {
    return code as PixelFormatCode;
  }
  throw new RangeError(`Unknown pixelFormat discriminant: ${code}`);
}

function codeToStreamEncodingCode(code: number): StreamEncodingCode {
  if (
    code >= StreamEncodingCode.ShmLease &&
    code <= StreamEncodingCode.WebRtc &&
    Number.isInteger(code)
  ) {
    return code as StreamEncodingCode;
  }
  throw new RangeError(`Unknown stream encoding discriminant: ${code}`);
}

function toDataView(buf: ArrayBuffer | Uint8Array, byteOffset = 0): DataView {
  if (byteOffset < 0) {
    throw new RangeError(`Negative byteOffset: ${byteOffset}`);
  }
  if (buf instanceof ArrayBuffer) {
    if (byteOffset > buf.byteLength) {
      throw new RangeError(
        `byteOffset ${byteOffset} exceeds ArrayBuffer length ${buf.byteLength}`,
      );
    }
    return new DataView(buf, byteOffset);
  }
  if (byteOffset > buf.byteLength) {
    throw new RangeError(
      `byteOffset ${byteOffset} exceeds Uint8Array length ${buf.byteLength}`,
    );
  }
  return new DataView(buf.buffer, buf.byteOffset + byteOffset, buf.byteLength - byteOffset);
}

function ensureTargetBuffer(
  size: number,
  target?: Uint8Array,
  byteOffset = 0,
): { out: Uint8Array; view: DataView } {
  const out = target ?? new Uint8Array(byteOffset + size);
  if (byteOffset < 0 || out.byteLength - byteOffset < size) {
    throw new RangeError(
      `Target buffer requires ${size} bytes at offset ${byteOffset}, got ${
        Math.max(0, out.byteLength - byteOffset)
      }`,
    );
  }
  return {
    out,
    view: new DataView(out.buffer, out.byteOffset + byteOffset, size),
  };
}

/** Decode a 32-byte little-endian `StreamFrameHeader` using zero-copy `DataView`. */
export function decodeStreamFrameHeader(
  buf: ArrayBuffer | Uint8Array,
  byteOffset = 0,
): StreamFrameHeader {
  const view = toDataView(buf, byteOffset);
  if (view.byteLength < STREAM_FRAME_HEADER_SIZE) {
    throw new RangeError(
      `StreamFrameHeader requires ${STREAM_FRAME_HEADER_SIZE} bytes, got ${view.byteLength}`,
    );
  }

  const magic = view.getUint32(0, true);
  if (magic !== STREAM_FRAME_MAGIC) {
    throw new RangeError(
      `Invalid StreamFrameHeader magic 0x${magic.toString(16).padStart(8, "0")}; expected 0x${
        STREAM_FRAME_MAGIC.toString(16).padStart(8, "0")
      }`,
    );
  }

  const version = view.getUint16(4, true);
  if (version !== STREAM_FRAME_VERSION) {
    throw new RangeError(
      `Unsupported StreamFrameHeader version ${version}; expected ${STREAM_FRAME_VERSION}`,
    );
  }

  const pixelFormat = codeToPixelFormatCode(view.getUint8(6));
  const encoding = codeToStreamEncodingCode(view.getUint8(7));

  return {
    magic,
    version,
    pixelFormat,
    encoding,
    surfaceHash: view.getBigUint64(8, true),
    seq: view.getBigUint64(16, true),
    width: view.getUint16(24, true),
    height: view.getUint16(26, true),
    stride: view.getUint16(28, true),
    tileCount: view.getUint16(30, true),
  };
}

/** Encode a `StreamFrameHeader` into a 32-byte little-endian `Uint8Array`. */
export function encodeStreamFrameHeader(
  header: StreamFrameHeaderInput,
  target?: Uint8Array,
  byteOffset = 0,
): Uint8Array {
  const { out, view } = ensureTargetBuffer(STREAM_FRAME_HEADER_SIZE, target, byteOffset);
  view.setUint32(0, (header.magic ?? STREAM_FRAME_MAGIC) >>> 0, true);
  view.setUint16(4, (header.version ?? STREAM_FRAME_VERSION) & 0xFFFF, true);
  view.setUint8(6, pixelFormatToCode(header.pixelFormat));
  view.setUint8(7, streamEncodingToCode(header.encoding));
  view.setBigUint64(8, BigInt.asUintN(64, header.surfaceHash), true);
  view.setBigUint64(16, BigInt.asUintN(64, header.seq), true);
  view.setUint16(24, header.width & 0xFFFF, true);
  view.setUint16(26, header.height & 0xFFFF, true);
  view.setUint16(28, header.stride & 0xFFFF, true);
  view.setUint16(30, header.tileCount & 0xFFFF, true);
  return out;
}

/** Decode a 16-byte little-endian `DirtyRectHeader` using zero-copy `DataView`. */
export function decodeDirtyRectHeader(
  buf: ArrayBuffer | Uint8Array,
  byteOffset = 0,
): DirtyRectHeader {
  const view = toDataView(buf, byteOffset);
  if (view.byteLength < DIRTY_RECT_HEADER_SIZE) {
    throw new RangeError(
      `DirtyRectHeader requires ${DIRTY_RECT_HEADER_SIZE} bytes, got ${view.byteLength}`,
    );
  }

  return {
    x: view.getUint16(0, true),
    y: view.getUint16(2, true),
    width: view.getUint16(4, true),
    height: view.getUint16(6, true),
    encoding: codeToStreamEncodingCode(view.getUint8(8)),
    flags: view.getUint8(9),
    reserved: view.getUint16(10, true),
    payloadLen: view.getUint32(12, true),
  };
}

/** Encode a `DirtyRectHeader` into a 16-byte little-endian `Uint8Array`. */
export function encodeDirtyRectHeader(
  header: DirtyRectHeaderInput,
  target?: Uint8Array,
  byteOffset = 0,
): Uint8Array {
  const { out, view } = ensureTargetBuffer(DIRTY_RECT_HEADER_SIZE, target, byteOffset);
  view.setUint16(0, header.x & 0xFFFF, true);
  view.setUint16(2, header.y & 0xFFFF, true);
  view.setUint16(4, header.width & 0xFFFF, true);
  view.setUint16(6, header.height & 0xFFFF, true);
  view.setUint8(8, streamEncodingToCode(header.encoding));
  view.setUint8(9, (header.flags ?? 0) & 0xFF);
  view.setUint16(10, (header.reserved ?? 0) & 0xFFFF, true);
  view.setUint32(12, header.payloadLen >>> 0, true);
  return out;
}

/** Decode a 12-byte little-endian `CopyRectOp` using zero-copy `DataView`. */
export function decodeCopyRectOp(
  buf: ArrayBuffer | Uint8Array,
  byteOffset = 0,
): CopyRectOp {
  const view = toDataView(buf, byteOffset);
  if (view.byteLength < COPY_RECT_OP_SIZE) {
    throw new RangeError(
      `CopyRectOp requires ${COPY_RECT_OP_SIZE} bytes, got ${view.byteLength}`,
    );
  }

  return {
    srcX: view.getUint16(0, true),
    srcY: view.getUint16(2, true),
    dstX: view.getUint16(4, true),
    dstY: view.getUint16(6, true),
    width: view.getUint16(8, true),
    height: view.getUint16(10, true),
  };
}

/** Encode a `CopyRectOp` into a 12-byte little-endian `Uint8Array`. */
export function encodeCopyRectOp(
  op: CopyRectOp,
  target?: Uint8Array,
  byteOffset = 0,
): Uint8Array {
  const { out, view } = ensureTargetBuffer(COPY_RECT_OP_SIZE, target, byteOffset);
  view.setUint16(0, op.srcX & 0xFFFF, true);
  view.setUint16(2, op.srcY & 0xFFFF, true);
  view.setUint16(4, op.dstX & 0xFFFF, true);
  view.setUint16(6, op.dstY & 0xFFFF, true);
  view.setUint16(8, op.width & 0xFFFF, true);
  view.setUint16(10, op.height & 0xFFFF, true);
  return out;
}

/** Reconstruct a tile from `prev` and an XOR `delta` (`prev[i] ^ delta[i]`). */
export function applyXorTile(prev: Uint8Array, delta: Uint8Array): Uint8Array {
  if (prev.length !== delta.length) {
    throw new RangeError(
      `XOR tile length mismatch: prev=${prev.length}, delta=${delta.length}`,
    );
  }
  const out = new Uint8Array(prev.length);
  for (let i = 0; i < prev.length; i++) {
    out[i] = (prev[i] ?? 0) ^ (delta[i] ?? 0);
  }
  return out;
}
