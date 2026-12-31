#!/bin/bash
# Builds "build/Micro DMX.app" with the driver inside.
# Signs with the first Developer ID certificate, or with SIGN_IDENTITY ("-" = ad hoc).
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' driver/Cargo.toml)
app="build/Micro DMX.app"
identity=${SIGN_IDENTITY:-$(security find-identity -v -p codesigning | awk '/Developer ID Application/ {print $2; exit}')}

# Keep the paths of this computer out of the binaries.
RUSTFLAGS="--remap-path-prefix=$HOME=/home/build --remap-path-prefix=$PWD=/src" \
    cargo build --release --locked --manifest-path driver/Cargo.toml

rm -rf "$app"
mkdir -p "$app/Contents/"{MacOS,Resources,Library/LaunchDaemons}
sed "s/VERSION/$version/" macos/Info.plist > "$app/Contents/Info.plist"
cp macos/com.jorisconrad.microdmx.driver.plist "$app/Contents/Library/LaunchDaemons/"
cp -R macos/Resources/ "$app/Contents/Resources/"
cp driver/target/release/ssmicro "$app/Contents/MacOS/"
xcrun swiftc -O -swift-version 6 -parse-as-library -module-name MicroDMX -target "$(uname -m)-apple-macos14.0" \
    -file-prefix-map "$PWD=/src" macos/Sources/*.swift -o "$app/Contents/MacOS/MicroDMX"
strip -S "$app/Contents/MacOS/MicroDMX"

timestamp=--timestamp
[[ ${identity:--} == - ]] && timestamp=--timestamp=none
codesign --force --options runtime $timestamp --identifier com.jorisconrad.microdmx.driver \
    --sign "${identity:--}" "$app/Contents/MacOS/ssmicro"
codesign --force --options runtime $timestamp --sign "${identity:--}" "$app"
codesign --verify --deep --strict "$app"
echo "Built $app $version"
