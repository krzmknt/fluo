#!/bin/sh
# 配布物の署名に使う自作の証明書を作り、ログインのキーチェーンに入れる。
# 配布物を作る端末で 1 度だけ実行する。費用はかからない。
#
#   sh scripts/make-cert.sh
#
# 途中で macOS がログインのパスワード(または Touch ID)を求める。証明書を
# 「コードの署名にだけ信頼する」と登録するためである。
#
# 環境変数:
#   FLUO_SIGN_IDENTITY  証明書の名前。省くと「Fluo Local Signing」。
#
# 証明書と秘密鍵はキーチェーンにだけ残る。作り直すと署名が変わり、権限の許可を
# 1 度やり直すことになるので、消さない。別の端末でも配布物を作るなら、
# キーチェーンアクセスで書き出して移す。
set -eu

name="${FLUO_SIGN_IDENTITY:-Fluo Local Signing}"
keychain="$HOME/Library/Keychains/login.keychain-db"

if security find-identity -p codesigning "$keychain" | grep -q "\"$name\""; then
	echo "make-cert: 「${name}」はもうある。何もしない"
	exit 0
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cat >"$work/cert.conf" <<EOF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $name
[ext]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
EOF

# macOS が備える openssl(LibreSSL)を使う。Homebrew の OpenSSL 3 が作る
# p12 は、security が読めないことがある。
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
	-config "$work/cert.conf" -keyout "$work/key.pem" -out "$work/cert.pem" 2>/dev/null
/usr/bin/openssl pkcs12 -export -inkey "$work/key.pem" -in "$work/cert.pem" \
	-name "$name" -out "$work/identity.p12" -passout pass:fluo

security import "$work/identity.p12" -k "$keychain" -P fluo -T /usr/bin/codesign
security add-trusted-cert -r trustRoot -p codeSign -k "$keychain" "$work/cert.pem"

echo "make-cert: 「${name}」を作った(10 年有効)"
echo "  次: sh scripts/dist.sh"
echo "  初回の署名で、codesign が鍵を使う許可を求める窓が出る。「常に許可」を選ぶ。"
