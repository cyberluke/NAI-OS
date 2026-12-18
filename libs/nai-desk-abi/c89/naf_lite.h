/*
 * naf_lite.h - Strict ANSI C89 NAF/1-Lite & StreamSeat Binary Wire Header
 *
 * SPDX-License-Identifier: MIT OR Apache-2.0
 *
 * Target compilers: Open Watcom v2, EGCS 1.1.2 / GCC 2.9x (-ansi -pedantic),
 * Microsoft Visual C++ 6.0, DJGPP, and modern GCC/Clang/MSVC.
 *
 * All multi-byte integer fields on the wire are little-endian.
 * Zero C99-only syntax (no slash-slash comments, no stdint.h dependency, no long long).
 */

#ifndef NAF_LITE_H
#define NAF_LITE_H

#include <limits.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* --------------------------------------------------------------------------
 * 1. Compiler Packing & Fixed-Width Fallbacks (ANSI C89)
 * -------------------------------------------------------------------------- */

#if defined(__GNUC__) || defined(__clang__)
#  define NAF_PACKED __attribute__((packed))
#else
#  define NAF_PACKED
#endif

typedef unsigned char  naf_u8_t;
typedef signed char    naf_i8_t;
typedef unsigned short naf_u16_t;
typedef signed short   naf_i16_t;

#if defined(UINT_MAX) && (UINT_MAX >= 0xFFFFFFFFUL)
typedef unsigned int   naf_u32_t;
typedef signed int     naf_i32_t;
#else
typedef unsigned long  naf_u32_t;
typedef signed long    naf_i32_t;
#endif

/* Strict C89 little-endian 64-bit unsigned pair (lo at +0, hi at +4). */
typedef struct naf_u64_s {
    naf_u32_t lo;
    naf_u32_t hi;
} naf_u64_t;

#define NAF_U64_INIT(lo_val, hi_val) { (naf_u32_t)(lo_val), (naf_u32_t)(hi_val) }

/* --------------------------------------------------------------------------
 * 2. Canonical Wire Constants & Magic Numbers
 * -------------------------------------------------------------------------- */

#define NAF_ABI_VERSION              1UL
#define NAF_FRAME_MAGIC              0x4E414631UL /* 'NAF1' */
#define NAF_FRAME_VERSION            1U
#define NAF_FRAME_HEADER_SIZE        32U

#define NAF_STREAM_FRAME_MAGIC       0x4E53544DUL /* 'NSTM' */
#define NAF_STREAM_FRAME_VERSION     1U
#define NAF_STREAM_FRAME_HEADER_SIZE 32U
#define NAF_DIRTY_RECT_HEADER_SIZE   16U
#define NAF_COPY_RECT_OP_SIZE        12U

#define NAF_DIRTY_RECT_FLAG_KEYFRAME  0x01U
#define NAF_DIRTY_RECT_FLAG_XOR_DELTA 0x02U

/* NAF/1 envelope message types for naf_frame_hdr_t.msg_type */
typedef enum naf_msg_type_e {
    NAF_MSG_HELLO        = 1,
    NAF_MSG_RPC_REQUEST  = 2,
    NAF_MSG_RPC_RESPONSE = 3,
    NAF_MSG_EVENT        = 4,
    NAF_MSG_STREAM_FRAME = 5,
    NAF_MSG_PING         = 6,
    NAF_MSG_PONG         = 7
} naf_msg_type_t;

/* Retro and legacy OS identifiers for nai_retro_seat.os_family */
typedef enum naf_os_family_e {
    NAF_OS_UNKNOWN      = 0,
    NAF_OS_WINDOWS_XP   = 1,
    NAF_OS_WINDOWS_2000 = 2,
    NAF_OS_WINDOWS_98   = 3,
    NAF_OS_LINUX_SUSE62 = 4,
    NAF_OS_OS2_WARP     = 5,
    NAF_OS_FREEDOS      = 6,
    NAF_OS_LINUX_XFCE   = 7
} naf_os_family_t;

/* Return status codes for nai_retro_seat callbacks */
typedef enum naf_status_e {
    NAF_OK                 = 0,
    NAF_ERR_INVALID_ARG    = -1,
    NAF_ERR_NOT_FOUND      = -2,
    NAF_ERR_LEASE_PREEMPT  = -3,
    NAF_ERR_BUFFER_TOO_SMALL = -4,
    NAF_ERR_UNSUPPORTED    = -5,
    NAF_ERR_TIMEOUT        = -6,
    NAF_ERR_IO             = -7
} naf_status_t;

/* --------------------------------------------------------------------------
 * 3. Enums Matching nai-desk-abi/src/stream.rs Discriminants Exactly
 * -------------------------------------------------------------------------- */

typedef enum naf_pixel_format_e {
    NAF_PIXEL_BGRA32   = 0,
    NAF_PIXEL_BGR24    = 1,
    NAF_PIXEL_RGB565   = 2,
    NAF_PIXEL_PAL8_VGA = 3,
    NAF_PIXEL_I420     = 4
} naf_pixel_format_t;

typedef enum naf_stream_encoding_e {
    NAF_ENC_SHM_LEASE = 0,
    NAF_ENC_COPY_RECT = 1,
    NAF_ENC_XOR_LZ4   = 2,
    NAF_ENC_ZRLE      = 3,
    NAF_ENC_MJPEG     = 4,
    NAF_ENC_XVID      = 5,
    NAF_ENC_WEBRTC    = 6
} naf_stream_encoding_t;

typedef enum naf_seat_lease_mode_e {
    NAF_LEASE_OPERATOR_OVERRIDE = 0,
    NAF_LEASE_AI_AUTONOMOUS     = 1,
    NAF_LEASE_PAUSED            = 2
} naf_seat_lease_mode_t;

/* --------------------------------------------------------------------------
 * 4. Packed Binary Wire Headers (Byte-for-Byte Parity with Rust/TypeScript)
 * -------------------------------------------------------------------------- */

#pragma pack(push, 1)

/* 32-byte NAF/1-Lite transport envelope header (magic = 'NAF1' 0x4E414631). */
typedef struct naf_frame_hdr_s {
    naf_u32_t magic;       /* +0  (4B): NAF_FRAME_MAGIC */
    naf_u16_t version;     /* +4  (2B): NAF_FRAME_VERSION */
    naf_u8_t  msg_type;    /* +6  (1B): naf_msg_type_t */
    naf_u8_t  flags;       /* +7  (1B): transport flags */
    naf_u32_t payload_len; /* +8  (4B): bytes following this header */
    naf_u32_t request_id;  /* +12 (4B): correlation id (0 for stream/event) */
    naf_u64_t hlc_wall_ms; /* +16 (8B): HLC wall clock (0 if dead CMOS) */
    naf_u32_t hlc_logical; /* +24 (4B): HLC logical counter */
    naf_u32_t crc32;       /* +28 (4B): optional IEEE CRC32 (0 if omitted) */
} NAF_PACKED naf_frame_hdr_t;

/* 32-byte StreamSeat frame header matching Rust StreamFrameHeader byte-for-byte. */
typedef struct naf_stream_frame_hdr_s {
    naf_u32_t magic;        /* +0  (4B): NAF_STREAM_FRAME_MAGIC ('NSTM') */
    naf_u16_t version;      /* +4  (2B): NAF_STREAM_FRAME_VERSION */
    naf_u8_t  pixel_format; /* +6  (1B): naf_pixel_format_t */
    naf_u8_t  encoding;     /* +7  (1B): naf_stream_encoding_t */
    naf_u64_t surface_hash; /* +8  (8B): stable FNV/hash of surface_id */
    naf_u64_t seq;          /* +16 (8B): monotonic frame sequence */
    naf_u16_t width;        /* +24 (2B): frame width in pixels */
    naf_u16_t height;       /* +26 (2B): frame height in pixels */
    naf_u16_t stride;       /* +28 (2B): scanline stride in bytes */
    naf_u16_t tile_count;   /* +30 (2B): number of dirty rect / copy ops */
} NAF_PACKED naf_stream_frame_hdr_t;

/* 16-byte dirty rectangle header matching Rust DirtyRectHeader byte-for-byte. */
typedef struct naf_dirty_rect_hdr_s {
    naf_u16_t x;           /* +0  (2B): tile origin X */
    naf_u16_t y;           /* +2  (2B): tile origin Y */
    naf_u16_t width;       /* +4  (2B): tile width in pixels */
    naf_u16_t height;      /* +6  (2B): tile height in pixels */
    naf_u8_t  encoding;    /* +8  (1B): naf_stream_encoding_t */
    naf_u8_t  flags;       /* +9  (1B): NAF_DIRTY_RECT_FLAG_* */
    naf_u16_t reserved;    /* +10 (2B): zero */
    naf_u32_t payload_len; /* +12 (4B): compressed/raw payload bytes */
} NAF_PACKED naf_dirty_rect_hdr_t;

/* 12-byte CopyRect blit op matching Rust CopyRectOp byte-for-byte. */
typedef struct naf_copy_rect_op_s {
    naf_u16_t src_x;  /* +0  (2B) */
    naf_u16_t src_y;  /* +2  (2B) */
    naf_u16_t dst_x;  /* +4  (2B) */
    naf_u16_t dst_y;  /* +6  (2B) */
    naf_u16_t width;  /* +8  (2B) */
    naf_u16_t height; /* +10 (2B) */
} NAF_PACKED naf_copy_rect_op_t;

#pragma pack(pop)

/* Compile-time wire size invariants (strict ANSI C89 static assertions). */
typedef char naf_assert_frame_hdr_size[(sizeof(naf_frame_hdr_t) == 32) ? 1 : -1];
typedef char naf_assert_stream_hdr_size[(sizeof(naf_stream_frame_hdr_t) == 32) ? 1 : -1];
typedef char naf_assert_dirty_rect_size[(sizeof(naf_dirty_rect_hdr_t) == 16) ? 1 : -1];
typedef char naf_assert_copy_rect_size[(sizeof(naf_copy_rect_op_t) == 12) ? 1 : -1];

/* --------------------------------------------------------------------------
 * 5. C89 nai_retro_seat Vtable & Host Types
 *    Ready for FreeDOS, Win98, Win2K, WinXP, OS/2 Warp, and SuSE 6.2.
 * -------------------------------------------------------------------------- */

typedef struct naf_rect_s {
    naf_i32_t x;
    naf_i32_t y;
    naf_u32_t width;
    naf_u32_t height;
} naf_rect_t;

typedef struct naf_surface_desc_s {
    naf_u32_t  surface_id;
    naf_u32_t  pid;
    naf_rect_t bounds;
    naf_u8_t   focused;
    naf_u8_t   minimized;
    naf_u8_t   reserved[2];
    char       app_id[64];
    char       title[128];
} naf_surface_desc_t;

typedef enum naf_ui_action_kind_e {
    NAF_UI_CLICK         = 1,
    NAF_UI_DOUBLE_CLICK  = 2,
    NAF_UI_TYPE_TEXT     = 3,
    NAF_UI_KEY_PRESS     = 4,
    NAF_UI_SCROLL        = 5,
    NAF_UI_FOCUS_ELEMENT = 6,
    NAF_UI_INVOKE        = 7
} naf_ui_action_kind_t;

typedef struct naf_ui_action_s {
    naf_u32_t  kind;         /* naf_ui_action_kind_t */
    naf_i32_t  x;
    naf_i32_t  y;
    naf_i32_t  delta_x;
    naf_i32_t  delta_y;
    naf_u8_t   button;       /* 0=left, 1=right, 2=middle */
    naf_u8_t   modifiers;    /* bitmask: 1=shift, 2=ctrl, 4=alt */
    naf_u8_t   reserved[2];
    char       element_id[64];
    char       text[256];
} naf_ui_action_t;

typedef struct naf_exec_req_s {
    const char *program;
    const char *args;
    const char *working_dir;
    naf_u32_t   timeout_ms;
    naf_u8_t    capture_output;
    naf_u8_t    reserved[3];
} naf_exec_req_t;

typedef struct naf_exec_res_s {
    naf_i32_t  exit_code;
    naf_u32_t  duration_ms;
    naf_u8_t   timed_out;
    naf_u8_t   reserved[3];
    char      *stdout_buf;
    naf_u32_t  stdout_cap;
    naf_u32_t  stdout_len;
    char      *stderr_buf;
    naf_u32_t  stderr_cap;
    naf_u32_t  stderr_len;
} naf_exec_res_t;

typedef struct nai_retro_seat {
    naf_u32_t abi_version; /* Must be NAF_ABI_VERSION (1) */
    naf_u32_t os_family;   /* naf_os_family_t */
    void     *ctx;         /* Opaque seat implementation state */

    int (*surface_list)(
        void               *ctx,
        naf_surface_desc_t *out_list,
        naf_u32_t           max_count,
        naf_u32_t          *out_count
    );

    int (*surface_capture_region)(
        void                   *ctx,
        naf_u32_t               surface_id,
        const naf_rect_t       *rect,
        naf_u8_t               *out_buf,
        naf_u32_t               buf_cap,
        naf_stream_frame_hdr_t *out_hdr
    );

    int (*ui_tree)(
        void      *ctx,
        naf_u32_t  surface_id,
        naf_u16_t  max_depth,
        char      *out_json,
        naf_u32_t  json_cap,
        naf_u32_t *out_len
    );

    int (*ui_act)(
        void                  *ctx,
        naf_u32_t              surface_id,
        const naf_ui_action_t *action
    );

    int (*exec_run)(
        void                 *ctx,
        const naf_exec_req_t *req,
        naf_exec_res_t       *res
    );
} nai_retro_seat_t;

#ifdef __cplusplus
}
#endif

#endif /* NAF_LITE_H */
