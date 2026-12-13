#!/usr/bin/env bash
# Builds the editor's C library (mitsuami's C API with MIMI_BTV_editor in it), compiles
# one of the examples against it and runs it, passing on a file to open:
#
#     crates/bemtvi-mitsuami-ffi-example/run.sh [c|cpp|raw] [file]
#
# c is editor.c (mitsuami's C helpers, the default), cpp editor.cpp (mitsuami.hpp), raw
# editor_raw.c (the bare C API). Needs cc or c++, and python3; on Linux, GTK 4, as
# bemtvi-gui does.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
which="${1:-c}"
[ $# -gt 0 ] && shift
case "$which" in
    c) source="$here/editor.c" compiler=(cc -std=c11) ;;
    cpp) source="$here/editor.cpp" compiler=(c++ -std=c++20) ;;
    raw) source="$here/editor_raw.c" compiler=(cc -std=c11) ;;
    *) echo "usage: $0 [c|cpp|raw] [file]" >&2; exit 2 ;;
esac

# The library, and from cargo's report the headers its build script gathered.
report="$(cd "$here" && cargo build -p bemtvi-mitsuami-ffi-example --message-format=json)"
read -r include library < <(python3 -c '
import json, sys
include = library = None
for line in sys.stdin:
    message = json.loads(line)
    if "bemtvi-mitsuami-ffi-example" not in message.get("package_id", ""):
        continue
    if message.get("reason") == "build-script-executed":
        include = message["out_dir"] + "/include"
    if message.get("reason") == "compiler-artifact" and "cdylib" in message["target"]["crate_types"]:
        library = next(f for f in message["filenames"] if f.endswith((".so", ".dylib")))
print(include, library)
' <<<"$report")

libs="$(dirname "$library")"
out="$libs/mimi-editor-$which"
"${compiler[@]}" -Wall -Wextra -I"$include" "$source" -L"$libs" -lbemtvi_editor -Wl,-rpath,"$libs" -o "$out"
exec "$out" "$@"
