#!/usr/bin/env bash
# Builds PdfCraft for macOS and packs it as a clapp, the macOS twin of clapp/pack.ps1:
#   clapp/out/com.breksos.pdfcraft-macos-<arm64|x64>.clapp and its .sha256
#
# Usage: clapp/pack-macos.sh <aarch64-apple-darwin|x86_64-apple-darwin> [--skip-build]
#
# The depot follows the Clatch package format: a deflated zip rooted at clatch.json, with only this
# platform's binaries, and a manifest whose `launch` names only `macos`.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target="${1:-}"
case "$target" in
  aarch64-apple-darwin) arch=arm64 ;;
  x86_64-apple-darwin) arch=x64 ;;
  *) echo "usage: $0 <aarch64-apple-darwin|x86_64-apple-darwin> [--skip-build]" >&2; exit 2 ;;
esac

if [ "${2:-}" != --skip-build ]; then
  # As in packaging/macos/package.sh: run on macOS 11 and later. Same packages, profile and features as pack.ps1.
  export MACOSX_DEPLOYMENT_TARGET=11.0
  (cd "$root" && cargo build --locked --release --target "$target" -p pdfcraft -p pdfcraft-agent)
fi
built="${CARGO_TARGET_DIR:-$root/target}/$target/release"

# The folder that becomes the package: only what is listed here goes in.
pkg="$root/clapp/pkg"
rm -rf "$pkg"
mkdir -p "$pkg/bin" "$pkg/assets" "$pkg/licenses"
cp "$root"/clapp/assets/*.png "$pkg/assets/"
cp "$built/pdfcraft" "$built/pdfcraft-agent" "$pkg/bin/"
chmod 755 "$pkg/bin/pdfcraft" "$pkg/bin/pdfcraft-agent"
# Stripping breaks the linker's signature, and Apple silicon runs nothing unsigned: sign again, ad hoc.
for b in pdfcraft-agent pdfcraft; do
  strip -x "$pkg/bin/$b"
  codesign --force --sign - "$pkg/bin/$b"
done
find "$root" -maxdepth 1 -type f \( -name 'LICENSE*' -o -name 'NOTICE*' -o -name 'ATTRIBUTION.md' -o -name 'THIRD*' \) \
  -exec cp {} "$pkg/licenses/" \;

out="$root/clapp/out"
mkdir -p "$out"
name="com.breksos.pdfcraft-macos-$arch.clapp"
rm -f "$out/$name" "$out/$name.sha256"

# The manifest is clatch.json with this depot's own OS in `launch`, then the zip (deflate only,
# executable bits kept).
python3 - "$root/clapp/clatch.json" "$pkg" "$out/$name" <<'PY'
import json, os, stat, sys, zipfile
manifest_path, pkg, dest = sys.argv[1:4]
with open(manifest_path, encoding="utf-8") as f:
    manifest = json.load(f)
launch = manifest.get("launch", {})
command = launch.get("windows", "bin/pdfcraft.exe")
if command.endswith(".exe"):
    command = command[: -len(".exe")]
new_launch = {"macos": command}
if "args" in launch:
    new_launch["args"] = launch["args"]
manifest["launch"] = new_launch
cli_bin = manifest.get("connector", {}).get("cliBin")
if cli_bin and cli_bin.endswith(".exe"):
    manifest["connector"]["cliBin"] = cli_bin[: -len(".exe")]
for path in [new_launch["macos"], manifest.get("connector", {}).get("cliBin", "")]:
    if path and not os.path.isfile(os.path.join(pkg, path)):
        sys.exit(f"the manifest names {path}, which the package does not have")
with open(os.path.join(pkg, "clatch.json"), "w", encoding="utf-8") as f:
    json.dump(manifest, f, indent=2)
    f.write("\n")
with zipfile.ZipFile(dest, "w", zipfile.ZIP_DEFLATED) as z:
    for base, dirs, files in os.walk(pkg):
        dirs.sort()
        for name in sorted(files):
            full = os.path.join(base, name)
            rel = os.path.relpath(full, pkg).replace(os.sep, "/")
            info = zipfile.ZipInfo.from_file(full, rel)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 3
            mode = 0o755 if os.access(full, os.X_OK) else 0o644
            info.external_attr = (stat.S_IFREG | mode) << 16
            with open(full, "rb") as src:
                z.writestr(info, src.read())
print(json.dumps(manifest["launch"]))
PY

(cd "$out" && shasum -a 256 "$name" >"$name.sha256")
ls -la "$out"
