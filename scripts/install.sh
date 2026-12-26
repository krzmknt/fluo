#!/bin/sh
# Fluo のインストール、更新、アンインストール。利用者の端末で 1 行で動かす。
#
#   インストールと更新:
#     curl -fsSL https://raw.githubusercontent.com/krzmknt/fluo/main/scripts/install.sh | sh
#   アンインストール:
#     curl -fsSL https://raw.githubusercontent.com/krzmknt/fluo/main/scripts/install.sh | sh -s -- uninstall
#
# macOS が初めから備えるコマンド(curl、shasum、tar、codesign、launchctl)だけで動き、
# 管理者の権限を求めない。置くのは利用者のホームの下だけである。
#   常駐アプリ        ~/Applications/Fluo.app
#   ログイン時の起動  ~/Library/LaunchAgents/io.github.krzmknt.fluo.plist
# 更新では、設定ファイル、ユーザー辞書、モデルのファイル、API キーに触れない。
# 音声認識モデルと言語モデルは、常駐アプリが起動の直後に取得する(進み具合はメニューバー表示に出る)。
#
# 環境変数(どれも省ける):
#   FLUO_VERSION     入れる版(例: 0.1.0)。省くと最新の版。
#   FLUO_BASE_URL    配布物の置き場所。省くと GitHub Releases の krzmknt/fluo。
#                    file:// も渡せる(手元で作った target/dist を試すとき)。
#   FLUO_APP_DIR     常駐アプリを置くディレクトリ。既定は ~/Applications。
#   FLUO_AGENT_DIR   ログイン時の起動の登録を置くディレクトリ。既定は ~/Library/LaunchAgents。
#   FLUO_NO_SYSTEM=1 launchctl とキーチェーンに触れない(試すときだけ使う)。
#   FLUO_CONFIG_DIR、FLUO_DATA_DIR、FLUO_LOG_DIR  常駐アプリと同じ。アンインストールで消す場所。
set -eu

label="io.github.krzmknt.fluo"
repo="krzmknt/fluo"

app_dir="${FLUO_APP_DIR:-$HOME/Applications}"
agent_dir="${FLUO_AGENT_DIR:-$HOME/Library/LaunchAgents}"
app="$app_dir/Fluo.app"
plist="$agent_dir/$label.plist"
domain="gui/$(id -u)"

say() { printf '%s\n' "fluo: $*"; }
fail() {
	printf '%s\n' "fluo: error: $*" >&2
	exit 1
}

use_system() { [ "${FLUO_NO_SYSTEM:-}" != "1" ]; }

check_machine() {
	[ "$(uname -s)" = "Darwin" ] || fail "Fluo runs only on macOS."
	# Rosetta の端末のアプリから動かしても、機種そのものを見る。
	if [ "$(uname -m)" != "arm64" ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" != "1" ]; then
		fail "Fluo needs a Mac with Apple silicon (M1 or later)."
	fi
	os=$(sw_vers -productVersion)
	major=$(echo "$os" | cut -d . -f 1)
	minor=$(echo "$os" | cut -d . -f 2)
	if [ "$major" -lt 14 ] || { [ "$major" -eq 14 ] && [ "${minor:-0}" -lt 2 ]; }; then
		fail "Fluo needs macOS 14.2 or later (this Mac has $os)."
	fi
	memory_gb=$(($(sysctl -n hw.memsize) / 1073741824))
	if [ "$memory_gb" -ge 16 ]; then
		say "Mac: macOS $os, ${memory_gb} GB memory (speech model: 1.6 GB, language model: 2.5 GB)"
	else
		say "Mac: macOS $os, ${memory_gb} GB memory (speech model: 0.6 GB, language model: 2.5 GB)"
	fi
	free_gb=$(($(df -k "$HOME" | awk 'NR==2 {print $4}') / 1048576))
	if [ "$free_gb" -lt 6 ]; then
		say "warning: only ${free_gb} GB free on disk; the models need about 5 GB."
	fi
}

base_url() {
	if [ -n "${FLUO_BASE_URL:-}" ]; then
		echo "${FLUO_BASE_URL%/}"
	elif [ -n "${FLUO_VERSION:-}" ]; then
		echo "https://github.com/$repo/releases/download/v${FLUO_VERSION#v}"
	else
		echo "https://github.com/$repo/releases/latest/download"
	fi
}

# 常駐アプリを止める。ログイン時の起動の登録を外すと、launchd は常駐アプリを終わらせる。
stop_app() {
	if use_system; then
		launchctl bootout "$domain/$label" 2>/dev/null || true
	fi
	# 登録の外から起動したもの(Finder から開いたなど)も止める。
	if [ -d "$app" ]; then
		pkill -f "$app/Contents/MacOS/fluo" 2>/dev/null || true
	fi
}

write_plist() {
	mkdir -p "$agent_dir"
	cat >"$plist.tmp" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>$label</string>
	<key>ProgramArguments</key>
	<array>
		<string>$app/Contents/MacOS/fluo</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>ThrottleInterval</key>
	<integer>10</integer>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
</dict>
</plist>
EOF
	plutil -lint "$plist.tmp" >/dev/null || fail "could not write $plist"
	mv "$plist.tmp" "$plist"
}

install_fluo() {
	check_machine
	base=$(base_url)
	work=$(mktemp -d "${TMPDIR:-/tmp}/fluo-install.XXXXXX")
	trap 'rm -rf "$work"' EXIT
	trap 'exit 1' INT TERM

	curl -fsSL --retry 3 -o "$work/latest.txt" "$base/latest.txt" ||
		fail "could not get $base/latest.txt"
	version=$(sed -n 's/^version=//p' "$work/latest.txt")
	file=$(sed -n 's/^file=//p' "$work/latest.txt")
	sha256=$(sed -n 's/^sha256=//p' "$work/latest.txt")
	[ -n "$version" ] && [ -n "$file" ] && [ -n "$sha256" ] ||
		fail "$base/latest.txt is not in the expected form"
	case "$file" in */* | .*) fail "unexpected file name in latest.txt: $file" ;; esac

	current=""
	if [ -x "$app/Contents/MacOS/fluo" ]; then
		current=$("$app/Contents/MacOS/fluo" --version 2>/dev/null | sed 's/^fluo //' || true)
	fi
	if [ -n "$current" ]; then
		say "updating Fluo $current -> $version"
	else
		say "installing Fluo $version"
	fi

	curl -fL --retry 3 --progress-bar -o "$work/$file" "$base/$file" ||
		fail "could not get $base/$file"
	actual=$(shasum -a 256 "$work/$file" | cut -d ' ' -f 1)
	[ "$actual" = "$sha256" ] ||
		fail "the checksum of $file does not match (expected $sha256, got $actual). Nothing was installed."

	mkdir -p "$work/unpacked"
	tar -xzf "$work/$file" -C "$work/unpacked"
	[ -d "$work/unpacked/Fluo.app" ] || fail "$file does not contain Fluo.app"
	codesign --verify --strict "$work/unpacked/Fluo.app" 2>/dev/null ||
		fail "the signature of Fluo.app is broken. Nothing was installed."
	# curl で取得したものに隔離の印は付かないが、別の方法で取得したときに備えて外す。
	xattr -dr com.apple.quarantine "$work/unpacked/Fluo.app" 2>/dev/null || true

	stop_app
	mkdir -p "$app_dir"
	rm -rf "$app.old"
	[ -d "$app" ] && mv "$app" "$app.old"
	mv "$work/unpacked/Fluo.app" "$app"
	rm -rf "$app.old"

	write_plist
	if use_system; then
		launchctl bootstrap "$domain" "$plist" 2>/dev/null ||
			launchctl kickstart -k "$domain/$label" ||
			fail "could not start Fluo (launchctl)"
	fi

	say "Fluo $version is installed in $app and starts at login."
	if [ -n "$current" ]; then
		say "Your config file, user dictionary, models and API keys were kept."
	else
		say "Next: click the Fluo icon in the menu bar and allow Accessibility and Microphone access."
		say "The speech model is downloading now; its progress is shown in the menu bar."
	fi
	say "Uninstall: curl -fsSL https://raw.githubusercontent.com/$repo/main/scripts/install.sh | sh -s -- uninstall"
}

uninstall_fluo() {
	config_dir="${FLUO_CONFIG_DIR:-$HOME/.config/fluo}"
	data_dir="${FLUO_DATA_DIR:-$HOME/Library/Application Support/fluo}"
	log_dir="${FLUO_LOG_DIR:-$HOME/Library/Logs/fluo}"

	stop_app
	rm -f "$plist"
	rm -rf "$app"
	rm -rf "$data_dir" "$log_dir" "$config_dir"
	# API キー(キーチェーンのサービス「fluo」)を消す。
	if use_system; then
		while security delete-generic-password -s fluo >/dev/null 2>&1; do :; done
	fi

	say "Fluo was removed: the app, the login item, models, logs, config file, user dictionary and API keys."
	say "To also remove the permissions you gave Fluo, run:"
	say "  tccutil reset Accessibility $label"
	say "  tccutil reset Microphone $label"
}

case "${1:-install}" in
install | update) install_fluo ;;
uninstall) uninstall_fluo ;;
*)
	echo "usage: install.sh [install|uninstall]" >&2
	exit 2
	;;
esac
