#!/bin/sh
# 常駐アプリの配布物を作る。使い方と出力は README.md の「配布物」を見る。
#
#   scripts/dist.sh
#
# 環境変数:
#   FLUO_SIGN_IDENTITY   署名に使う証明書の名前(codesign の --sign に渡す値)。
#                        省くと、自作の証明書「Fluo Local Signing」
#                        (scripts/make-cert.sh で作る)を使う。それもキーチェーンに
#                        ないときは、その場かぎりの署名(ad-hoc)になる。その場かぎりの
#                        署名は版ごとに変わり、権限の許可が残らないので、配布には使わない。
#                        「-」を渡すと、必ずその場かぎりの署名にする。
#   FLUO_NOTARY_PROFILE  Apple の公証に出すときの、キーチェーンに保存した資格情報の名前
#                        (xcrun notarytool store-credentials で保存したもの)。
#                        開発者の証明書で署名するときだけ使う。省くと公証しない。
set -eu

cd "$(dirname "$0")/.."
root=$(pwd)

local_cert="Fluo Local Signing"
identity="${FLUO_SIGN_IDENTITY:-}"
if [ -z "$identity" ]; then
	if security find-identity -p codesigning 2>/dev/null | grep -q "\"$local_cert\""; then
		identity="$local_cert"
	else
		identity="-"
	fi
fi
notary_profile="${FLUO_NOTARY_PROFILE:-}"

if [ "$(uname -s)" != "Darwin" ] || [ "$(uname -m)" != "arm64" ]; then
	echo "dist: macOS(Apple Silicon)でだけ作れる" >&2
	exit 1
fi

# 版の番号は、ワークスペースの Cargo.toml の version だけを元にする。
version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' Cargo.toml)
if [ -z "$version" ]; then
	echo "dist: Cargo.toml の [workspace.package] に version がない" >&2
	exit 1
fi

out="$root/target/dist"
app="$out/Fluo.app"
archive="Fluo-$version-aarch64.tar.gz"

if ! command -v cmake >/dev/null 2>&1; then
	echo "dist: cmake がない。LLM 整形のライブラリのビルドに要る(例: brew install cmake)" >&2
	exit 1
fi

echo "dist: Fluo $version を作る"

export MACOSX_DEPLOYMENT_TARGET=14.2
cargo build --release --locked -p fluo --target aarch64-apple-darwin
bin="$root/target/aarch64-apple-darwin/release/fluo"

rm -rf "$out"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

cp "$bin" "$app/Contents/MacOS/fluo"
sed "s/@VERSION@/$version/g" dist/Info.plist >"$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist" >/dev/null

# 絵: dist/icon.svg から、各大きさの PNG を経て icns を作る。
iconset="$out/Fluo.iconset"
mkdir -p "$iconset"
if ! sips -s format png -z 1024 1024 dist/icon.svg --out "$iconset/icon_512x512@2x.png" >/dev/null 2>&1; then
	# sips が SVG を読めない macOS では、Quick Look で PNG にする。
	qlmanage -t -s 1024 -o "$iconset" dist/icon.svg >/dev/null 2>&1
	mv "$iconset/icon.svg.png" "$iconset/icon_512x512@2x.png"
fi
for size in 16 32 128 256 512; do
	sips -z "$size" "$size" "$iconset/icon_512x512@2x.png" \
		--out "$iconset/icon_${size}x${size}.png" >/dev/null
done
for size in 16 128 256; do
	double=$((size * 2))
	cp "$iconset/icon_${double}x${double}.png" "$iconset/icon_${size}x${size}@2x.png"
done
sips -z 64 64 "$iconset/icon_512x512@2x.png" --out "$iconset/icon_32x32@2x.png" >/dev/null
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Fluo.icns"
rm -rf "$iconset"

# 組み込んだ OSS ライブラリのライセンスの表示。
sh scripts/licenses.sh >"$app/Contents/Resources/THIRD-PARTY-LICENSES.txt"

# 署名。識別子は Info.plist の CFBundleIdentifier と同じにし、版をまたいで変えない。
if [ "$identity" = "-" ]; then
	echo "dist: 注意: その場かぎりの署名で作る。権限の許可は更新をまたいで残らない" >&2
	codesign --force --sign - --identifier io.github.krzmknt.fluo "$app"
else
	case "$identity" in
	"Developer ID Application:"*)
		# 開発者の証明書。公証に通るよう、強化した実行時の保護と時刻の印を付ける。
		codesign --force --sign "$identity" --identifier io.github.krzmknt.fluo \
			--options runtime --timestamp --entitlements dist/Fluo.entitlements "$app"
		;;
	*)
		# 自作の証明書。公証には出さないので、保護と時刻の印は付けない。
		codesign --force --sign "$identity" --identifier io.github.krzmknt.fluo \
			--timestamp=none "$app"
		;;
	esac
fi
codesign --verify --strict --verbose=2 "$app"

# 公証(開発者の証明書で署名したときだけ意味がある)。
if [ -n "$notary_profile" ]; then
	ditto -c -k --keepParent "$app" "$out/notarize.zip"
	xcrun notarytool submit "$out/notarize.zip" --keychain-profile "$notary_profile" --wait
	xcrun stapler staple "$app"
	rm -f "$out/notarize.zip"
fi

# 配布物にまとめ、検査値を出す。
(cd "$out" && COPYFILE_DISABLE=1 tar -czf "$archive" Fluo.app)
sha256=$(shasum -a 256 "$out/$archive" | cut -d ' ' -f 1)
echo "$sha256  $archive" >"$out/$archive.sha256"

# 最新の版の知らせ。インストールのスクリプトは、置き場所のこのファイルから
# 最新の版、配布物の名前、検査値を得る。
cat >"$out/latest.txt" <<EOF
version=$version
file=$archive
sha256=$sha256
EOF

# 配布物を展開し直して、中身の署名が壊れていないことを確かめる。
check=$(mktemp -d)
tar -xzf "$out/$archive" -C "$check"
codesign --verify --strict "$check/Fluo.app"
rm -rf "$check"

echo "dist: できた"
echo "  $out/$archive"
echo "  $out/$archive.sha256"
echo "  $out/latest.txt"
codesign -dvv "$app" 2>&1 | grep -E '^(Identifier|Authority|TeamIdentifier|Signature)' | sed 's/^/  /'
# 署名の条件。権限の許可はこれに結び付く。版を上げても同じ行が出れば、許可は残る。
codesign -d -r- "$app" 2>/dev/null | sed 's/^/  /'
