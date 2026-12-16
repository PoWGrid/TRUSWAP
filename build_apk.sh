#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

# TRUSWAP Pure Native Rust APK Builder (cargo-apk)
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
export ANDROID_NDK_ROOT="${ANDROID_NDK_ROOT:-$ANDROID_HOME/ndk/26.2.11394342}"
export NDK_HOME="$ANDROID_NDK_ROOT"

KEYSTORE_PATH="${TRUSWAP_KEYSTORE_PATH:-$HOME/.android/truswap-release.keystore}"
KEYSTORE_PASSWORD="${TRUSWAP_KEYSTORE_PASSWORD:-}"
KEY_PASSWORD="${TRUSWAP_KEY_PASSWORD:-$KEYSTORE_PASSWORD}"

if [ -z "$KEYSTORE_PASSWORD" ] || [ -z "$KEY_PASSWORD" ]; then
    echo "Error: Set TRUSWAP_KEYSTORE_PASSWORD and TRUSWAP_KEY_PASSWORD environment variables before building." >&2
    exit 1
fi

export CARGO_APK_RELEASE_KEYSTORE="$KEYSTORE_PATH"
export CARGO_APK_RELEASE_KEYSTORE_PASSWORD="$KEYSTORE_PASSWORD"

PLATFORM_API="${ANDROID_PLATFORM_API:-34}"
BUILD_TOOLS_VERSION="${ANDROID_BUILD_TOOLS_VERSION:-34.0.0}"
KEY_ALIAS="${TRUSWAP_KEY_ALIAS:-truswap-release}"
AAPT2="$ANDROID_HOME/build-tools/$BUILD_TOOLS_VERSION/aapt2"
ZIPALIGN="$ANDROID_HOME/build-tools/$BUILD_TOOLS_VERSION/zipalign"
APKSIGNER="$ANDROID_HOME/build-tools/$BUILD_TOOLS_VERSION/apksigner"
ANDROID_JAR="$ANDROID_HOME/platforms/android-$PLATFORM_API/android.jar"
DEX_TMP_DIR=""
TMP_APK_DIR=""

cleanup() {
    if [ -n "$DEX_TMP_DIR" ] && [ -d "$DEX_TMP_DIR" ]; then
        rm -rf "$DEX_TMP_DIR"
    fi
    if [ -n "$TMP_APK_DIR" ] && [ -d "$TMP_APK_DIR" ]; then
        rm -rf "$TMP_APK_DIR"
    fi
}
trap cleanup EXIT

if [ ! -f "$ANDROID_JAR" ]; then
    echo "Error: android.jar not found at $ANDROID_JAR (set ANDROID_HOME/ANDROID_PLATFORM_API)" >&2
    exit 1
fi
for tool in "$AAPT2" "$ZIPALIGN" "$APKSIGNER"; do
    if [ ! -x "$tool" ]; then
        echo "Error: required Android build tool missing or not executable: $tool" >&2
        exit 1
    fi
done

D8_BIN="${ANDROID_D8:-}"
if [ -z "$D8_BIN" ] && [ -x "$ANDROID_HOME/build-tools/35.0.0/d8" ]; then
    D8_BIN="$ANDROID_HOME/build-tools/35.0.0/d8"
elif [ -z "$D8_BIN" ]; then
    D8_BIN="$ANDROID_HOME/build-tools/$BUILD_TOOLS_VERSION/d8"
fi

SHOULD_REBUILD_DEX=0
if [ "${TRUSWAP_REBUILD_DEX:-0}" = "1" ] || [ ! -f "src/tru_chrome_client.dex" ] || [ "src/TruChromeClient.java" -nt "src/tru_chrome_client.dex" ]; then
    SHOULD_REBUILD_DEX=1
elif command -v git >/dev/null 2>&1 && [ -n "$(git status --porcelain -- src/TruChromeClient.java 2>/dev/null || true)" ]; then
    SHOULD_REBUILD_DEX=1
fi

if [ "$SHOULD_REBUILD_DEX" = "1" ] && [ -f "src/TruChromeClient.java" ]; then
    if ! command -v javac >/dev/null 2>&1 || [ ! -x "$D8_BIN" ]; then
        echo "Error: javac and d8 are required to rebuild src/tru_chrome_client.dex" >&2
        exit 1
    fi
    echo "=== Rebuilding src/tru_chrome_client.dex from src/TruChromeClient.java ==="
    DEX_TMP_DIR="$(mktemp -d)"
    javac --release 8 -Xlint:-options -cp "$ANDROID_JAR" -d "$DEX_TMP_DIR" src/TruChromeClient.java
    "$D8_BIN" --release --min-api 26 --lib "$ANDROID_JAR" --output "$DEX_TMP_DIR" "$DEX_TMP_DIR"/com/powgrid/truswap/*.class
    cp "$DEX_TMP_DIR/classes.dex" src/tru_chrome_client.dex
fi

echo "=== Verifying Cargo.lock synchronization (--locked) ==="
cargo metadata --locked --format-version 1 >/dev/null
LOCK_SHA_BEFORE="$(sha256sum Cargo.lock)"

echo "=== Building TRUSWAP Native Android APK (cargo-apk) ==="
cargo apk build --release --lib

LOCK_SHA_AFTER="$(sha256sum Cargo.lock)"
if [ "$LOCK_SHA_BEFORE" != "$LOCK_SHA_AFTER" ]; then
    echo "Error: Cargo.lock changed during cargo-apk build!" >&2
    exit 1
fi

OUTPUT_APK="target/release/apk/truswap.apk"
UNALIGNED_APK="target/release/apk/truswap-unaligned.apk"
MANIFEST_XML="target/release/apk/AndroidManifest.xml"

if [ -f "$UNALIGNED_APK" ] && [ -f "$MANIFEST_XML" ]; then
    echo "=== Injecting networkSecurityConfig, allowBackup=false & dataExtractionRules into AndroidManifest.xml ==="
    TMP_APK_DIR="$(mktemp -d)"

    PATCHED_MANIFEST="$TMP_APK_DIR/AndroidManifest.xml"
    python3 - "$MANIFEST_XML" "$PATCHED_MANIFEST" <<'PYEOF'
import sys, xml.etree.ElementTree as ET

src_path, dst_path = sys.argv[1], sys.argv[2]
ANDROID_NS = "http://schemas.android.com/apk/res/android"
ET.register_namespace("android", ANDROID_NS)
tree = ET.parse(src_path)
root = tree.getroot()
app = root.find("application")
if app is None:
    raise RuntimeError("<application> element missing in AndroidManifest.xml")
app.attrib.pop(f"{{{ANDROID_NS}}}usesCleartextTraffic", None)
app.set(f"{{{ANDROID_NS}}}hasCode", "true")
app.set(f"{{{ANDROID_NS}}}networkSecurityConfig", "@xml/network_security_config")
app.set(f"{{{ANDROID_NS}}}allowBackup", "false")
app.set(f"{{{ANDROID_NS}}}dataExtractionRules", "@xml/data_extraction_rules")
tree.write(dst_path, encoding="utf-8", xml_declaration=True)
PYEOF

    "$AAPT2" compile --dir res -o "$TMP_APK_DIR/res.zip"
    "$AAPT2" link \
        -I "$ANDROID_JAR" \
        --manifest "$PATCHED_MANIFEST" \
        --auto-add-overlay \
        -R "$TMP_APK_DIR/res.zip" \
        -o "$TMP_APK_DIR/linked.apk"

    unzip -q "$UNALIGNED_APK" "lib/*" -d "$TMP_APK_DIR/native_libs"
    if [ -f "src/tru_chrome_client.dex" ]; then
        cp -f "src/tru_chrome_client.dex" "$TMP_APK_DIR/native_libs/classes.dex"
    fi
    (cd "$TMP_APK_DIR/native_libs" && zip -q -r "$TMP_APK_DIR/linked.apk" .)

    "$ZIPALIGN" -f -p 4 "$TMP_APK_DIR/linked.apk" "$OUTPUT_APK"

    echo "=== Verifying Compiled Manifest Security Attributes ==="
    XML_TREE="$("$AAPT2" dump xmltree "$OUTPUT_APK" --file AndroidManifest.xml)"
    echo "$XML_TREE" | grep -Eq "hasCode.*(=true|\(type 0x12\)0xffffffff|\(type 0x12\)0x1)" || {
        echo "Error: compiled AndroidManifest.xml missing hasCode=true (classes.dex would be ignored by ART)!" >&2
        exit 1
    }
    echo "$XML_TREE" | grep -q "networkSecurityConfig" || {
        echo "Error: compiled AndroidManifest.xml missing networkSecurityConfig!" >&2
        exit 1
    }
    echo "$XML_TREE" | grep -Eq "allowBackup.*(=false|\(type 0x12\)0x0)" || {
        echo "Error: compiled AndroidManifest.xml missing allowBackup=false!" >&2
        exit 1
    }
    echo "$XML_TREE" | grep -q "dataExtractionRules" || {
        echo "Error: compiled AndroidManifest.xml missing dataExtractionRules!" >&2
        exit 1
    }
    if echo "$XML_TREE" | grep -q "usesCleartextTraffic"; then
        echo "Error: compiled AndroidManifest.xml still contains usesCleartextTraffic!" >&2
        exit 1
    fi

    echo "=== Signing TRUSWAP Release APK with Production Keystore (v2/v3) ==="
    export TRUSWAP_KEYSTORE_PASSWORD="$KEYSTORE_PASSWORD"
    export TRUSWAP_KEY_PASSWORD="$KEY_PASSWORD"
    "$APKSIGNER" sign \
        --ks "$KEYSTORE_PATH" \
        --ks-pass "env:TRUSWAP_KEYSTORE_PASSWORD" \
        --ks-key-alias "$KEY_ALIAS" \
        --key-pass "env:TRUSWAP_KEY_PASSWORD" \
        --v1-signing-enabled false \
        --v2-signing-enabled true \
        --v3-signing-enabled true \
        "$OUTPUT_APK"

    echo "=== APK Successfully Built & Signed ==="
    ls -lh "$OUTPUT_APK"
    "$APKSIGNER" verify --verbose --print-certs "$OUTPUT_APK"
    echo "Path: $(realpath "$OUTPUT_APK")"
else
    echo "Error: Built APK artifacts not found ($UNALIGNED_APK / $MANIFEST_XML)!" >&2
    exit 1
fi
