#!/bin/sh
set -eu
exec cargo build --release --locked -p mochiba-gatehouse "$@"
