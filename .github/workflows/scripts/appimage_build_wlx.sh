#!/bin/sh
set -eu

cargo build --release
chmod +x ../target/release/wayvr-lite-md3
cp ../target/release/wayvr-lite-md3 "${APPDIR}/usr/bin"
