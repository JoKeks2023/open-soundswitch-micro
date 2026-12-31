#!/bin/bash
# Builds "build/Micro DMX.app" with the driver inside.
# Signs with the first Developer ID certificate, or with SIGN_IDENTITY ("-" = ad hoc).
#
# build.sh --serial-port adds the driver extension with the serial port that Lightkey and OLA find.
# Apple allows it only on Macs registered in the developer account that is signed in to Xcode;
# DEVELOPMENT_TEAM and BUNDLE_ID select another account.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' driver/Cargo.toml)
app="build/Micro DMX.app"
identity=${SIGN_IDENTITY:-$(security find-identity -v -p codesigning | awk '/Developer ID Application/ {print $2; exit}')}

# Keep the paths of this computer out of the binaries.
RUSTFLAGS="--remap-path-prefix=$HOME=/home/build --remap-path-prefix=$PWD=/src" \
    cargo build --release --locked --manifest-path driver/Cargo.toml

if [[ ${1:-} == --serial-port ]]; then
    # macOS remembers which kind of certificate the background driver was first installed with and
    # refuses to start it with another one. So it gets the same as in the build without extension.
    codesign --force --options runtime --timestamp --identifier com.jorisconrad.microdmx.driver \
        --sign "${identity:-Apple Development}" driver/target/release/ssmicro
    build() {
        xcodebuild -project macos/MicroDMX.xcodeproj -scheme "$1" -destination "$2" -configuration Release \
            -derivedDataPath build/xcode -allowProvisioningUpdates -quiet build \
            MARKETING_VERSION="$version" CURRENT_PROJECT_VERSION="$version" \
            ${DEVELOPMENT_TEAM:+DEVELOPMENT_TEAM="$DEVELOPMENT_TEAM"} ${BUNDLE_ID:+BUNDLE_ID="$BUNDLE_ID"}
    }
    # Built on its own first, the extension gets a profile that contains this Mac.
    build SerialPort 'platform=macOS,variant=DriverKit,name=My Mac'
    build MicroDMX 'platform=macOS,name=My Mac'
    app="build/xcode/Build/Products/Release/Micro DMX.app"
    codesign --verify --deep --strict "$app"
    echo "Built $app $version with serial port"
    exit
fi

rm -rf "$app"
mkdir -p "$app/Contents/"{MacOS,Resources,Library/LaunchDaemons}
sed "s/\$(MARKETING_VERSION)/$version/" macos/Info.plist > "$app/Contents/Info.plist"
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
