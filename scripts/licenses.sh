#!/bin/sh
# 常駐アプリに組み込む OSS ライブラリのライセンスの表示を、標準出力へ書く。
# 使い方: sh scripts/licenses.sh > THIRD-PARTY-LICENSES.txt
set -eu

cd "$(dirname "$0")/.."

registry="${CARGO_HOME:-$HOME/.cargo}/registry/src"

echo "Fluo が組み込んでいる OSS ライブラリと、そのライセンス"
echo "======================================================"
echo

# 実行ファイルに入る依存だけを並べる(テスト用とビルド用の依存は除く)。
# 自作のパッケージ(パスを持つ行)は除く。
list=$(cargo tree -p fluo -e normal --target aarch64-apple-darwin --locked \
	--prefix none --format '{p}|{l}' |
	grep -v ' (/' |
	sed -e 's/ (proc-macro)//' -e 's/ (\*)$//' |
	sort -u)

echo "一覧(名前 版: ライセンス)"
echo "--------------------------"
echo "$list" | while IFS='|' read -r pkg license; do
	echo "$pkg: ${license:-不明}"
done
echo

missing=""
echo "$list" | while IFS='|' read -r pkg license; do
	name=${pkg% v*}
	version=${pkg##* v}
	dir=$(ls -d "$registry"/*/"$name-$version" 2>/dev/null | head -n 1 || true)

	echo "======================================================"
	echo "$name $version"
	echo "ライセンス: ${license:-不明}"
	echo "======================================================"
	if [ -z "$dir" ]; then
		echo "(ソースが手元になく、ライセンスの文を載せられなかった)"
		echo
		continue
	fi
	files=$(find "$dir" -maxdepth 3 -type f \
		\( -iname 'LICENSE*' -o -iname 'LICENCE*' -o -iname 'COPYING*' \
		-o -iname 'NOTICE*' -o -iname 'UNLICENSE*' \) | sort)
	if [ -z "$files" ]; then
		echo "(パッケージにライセンスの文のファイルがない。上のライセンス名に従う)"
		echo
		continue
	fi
	echo "$files" | while read -r f; do
		echo "--- ${f#"$dir"/} ---"
		cat "$f"
		echo
	done
done
