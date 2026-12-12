#!/usr/bin/env bash
# Builds editor.c's library (mitsuami's C API with MIMI_BTV_editor), compiles editor.c
# against it and runs it, passing on its arguments (a file to open):
#
#     crates/bemtvi-mitsuami-ffi/examples/run-editor.sh [file]
#
# Needs a C compiler (cc) and python3; on Linux, GTK 4, as bemtvi-gui does.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
crate="$(dirname "$here")"
cd "$crate"

cargo build --example editor_library
target="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
# mitsuami-ffi's headers, from the checkout cargo built it from.
core="$(cargo metadata --format-version 1 | python3 -c '
import json, os, sys
for p in json.load(sys.stdin)["packages"]:
    if p["name"] == "mitsuami-ffi":
        print(os.path.join(os.path.dirname(p["manifest_path"]), "include"))
        break
')"
libs="$target/debug/examples"
out="$libs/mimi-editor"
cc -std=c11 -Wall -Wextra -I"$crate/include" -I"$core" "$here/editor.c" \
    -L"$libs" -leditor_library -Wl,-rpath,"$libs" -o "$out"
exec "$out" "$@"
