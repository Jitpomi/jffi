#!/bin/bash
# Run on a logged-in Mac. A different copy with the same ID must stay alive.
set -eu
dir=$(mktemp -d)
cleanup() {
    for pid in ${other:-} ${first:-} ${second:-}; do
        case "$(ps -p "$pid" -o comm= || true)" in *"$dir/"*) kill "$pid" || true ;; esac
    done
    rm -rf "$dir"
}
trap cleanup EXIT
app="$dir/Fixture.app"
mkdir -p "$app/Contents/MacOS"
cat > "$app/Contents/Info.plist" <<PLIST
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>org.jffi.fixture.p$$</string>
<key>CFBundleExecutable</key><string>Fixture</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSUIElement</key><true/>
</dict></plist>
PLIST
echo 'import AppKit
NSApplication.shared.run()' > "$dir/main.swift"
xcrun swiftc "$dir/main.swift" -o "$app/Contents/MacOS/Fixture"
codesign -s - --force "$app"
ditto "$app" "$dir/Other.app"
launch() {
    result=$(JFFI_RUN_APP="$1" xcrun swift -e "$(cat "$(dirname "$0")/../src/commands/relaunch.swift")") || exit 1
    echo "$result" >&2
    [[ "$result" =~ PID\ ([0-9]+) ]] || exit 1
    echo "${BASH_REMATCH[1]}"
}
other=$(launch "$dir/Other.app")
first=$(launch "$app")
second=$(launch "$app")
[[ "$first" != "$second" ]]
if kill -0 "$first" 2>/dev/null; then exit 1; fi
kill -0 "$other" "$second"
