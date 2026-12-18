"""Minimal Python ctypes example for the SwiftDB C ABI.

Build the native library first with:
    cargo build --release -p swiftdb-ffi
"""

import ctypes
import json
from pathlib import Path
import sys


def load_swiftdb(library_path: str):
    library = ctypes.CDLL(library_path)
    library.swiftdb_open.argtypes = [ctypes.c_char_p]
    library.swiftdb_open.restype = ctypes.c_void_p
    library.swiftdb_call.argtypes = [ctypes.c_uint64, ctypes.c_char_p]
    library.swiftdb_call.restype = ctypes.c_void_p
    library.swiftdb_close.argtypes = [ctypes.c_uint64]
    library.swiftdb_close.restype = ctypes.c_void_p
    library.swiftdb_string_free.argtypes = [ctypes.c_void_p]
    library.swiftdb_string_free.restype = None
    return library


def response(library, pointer):
    if not pointer:
        raise RuntimeError("SwiftDB returned a null response pointer")
    try:
        result = json.loads(ctypes.string_at(pointer).decode("utf-8"))
    finally:
        library.swiftdb_string_free(pointer)
    if not result["ok"]:
        raise RuntimeError(result["error"])
    return result["result"]


def call(library, handle, request):
    encoded = json.dumps(request, separators=(",", ":")).encode("utf-8")
    return response(library, library.swiftdb_call(handle, encoded))


def main():
    if len(sys.argv) != 3:
        raise SystemExit("usage: example.py <native-library> <database-file>")
    library = load_swiftdb(sys.argv[1])
    opened = response(library, library.swiftdb_open(
        str(Path(sys.argv[2]).resolve()).encode("utf-8")
    ))
    handle = opened["handle"]
    try:
        call(library, handle, {
            "op": "replace",
            "collection": "users",
            "id": "user-1",
            "document": {"name": "Ada", "active": True},
        })
        print(call(library, handle, {
            "op": "get", "collection": "users", "id": "user-1"
        }))
    finally:
        response(library, library.swiftdb_close(handle))


if __name__ == "__main__":
    main()
