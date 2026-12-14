#!/usr/bin/env bash
# Builds the examples' C library (mitsuami's C API) and the editor's plug-in
# (MIMI_BTV_editor), puts the plug-in where the library looks for them, compiles one of
# the examples against the library and runs it, passing on a file to open:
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

# The library and the plug-in, and from cargo's report the headers the library's build
# script gathered.
report="$(cd "$here" && cargo build -p bemtvi-mitsuami-ffi-example -p bemtvi-mitsuami-ffi --message-format=json)"
read -r include library plugin < <(python3 -c '
import json, sys
include = library = plugin = None
for line in sys.stdin:
    message = json.loads(line)
    example = "bemtvi-mitsuami-ffi-example" in message.get("package_id", "")
    if example and message.get("reason") == "build-script-executed":
        include = message["out_dir"] + "/include"
    if message.get("reason") == "compiler-artifact" and "cdylib" in message["target"]["crate_types"]:
        built = next(f for f in message["filenames"] if f.endswith((".so", ".dylib")))
        if example:
            library = built
        elif message["target"]["name"] == "mimi_btv":
            plugin = built
print(include, library, plugin)
' <<<"$report")

libs="$(dirname "$library")"
# Where the library loads plug-ins from: mitsuami/extensions beside it.
mkdir -p "$libs/mitsuami/extensions"
cp -p "$plugin" "$libs/mitsuami/extensions/"
out="$libs/mimi-editor-$which"
"${compiler[@]}" -Wall -Wextra -I"$include" "$source" -L"$libs" -lbemtvi_editor -Wl,-rpath,"$libs" -o "$out"
exec "$out" "$@"
