"""Probe one Python interpreter for the LUSI OpenVINO Whisper companion contract.

NAI OS uses this when wiring `whisper_openvino_python` for the LUSI box. The
0.8.0 gateway requires the patched GenAI `WhisperDecodedResults` metrics
(`avg_logprobs` / `no_speech_probs`); an interpreter that merely imports
`openvino_genai` is not enough.

Exit codes:
  0  probe ran; inspect the JSON `ok` field
  2  the interpreter cannot import the OpenVINO pair
"""

from __future__ import annotations

import json
import sys

try:
    from importlib.metadata import version

    import openvino
    import openvino_genai
    from openvino import Core
except Exception as exc:  # noqa: BLE001 - probe must report, never traceback
    print(json.dumps({"ok": False, "error": f"{type(exc).__name__}: {exc}"}))
    raise SystemExit(2)

native = getattr(openvino_genai, "py_openvino_genai", openvino_genai)
whisper_cls = (
    getattr(native, "WhisperDecodedResults", None)
    or getattr(openvino_genai, "WhisperDecodedResults", None)
    or getattr(openvino_genai, "ASRDecodedResults", None)
)
fields = set(dir(whisper_cls)) if whisper_cls is not None else set()
semantics = (
    "ov-genai-whisper-logprob-v1"
    if {"avg_logprobs", "no_speech_probs"} <= fields
    else "legacy-constant-1f"
)

print(
    json.dumps(
        {
            "ok": semantics == "ov-genai-whisper-logprob-v1",
            "python": sys.executable,
            "pythonVersion": ".".join(str(part) for part in sys.version_info[:3]),
            "openvino": version("openvino"),
            "openvinoGenai": version("openvino-genai"),
            "whisperSemantics": semantics,
            "devices": [str(device) for device in Core().available_devices],
        }
    )
)
