#!/bin/sh
# Writes the runtime UI config from API_HOST at container start (run by the nginx image entrypoint).
set -eu
escaped=$(printf '%s' "${API_HOST:-}" | sed 's/\\/\\\\/g; s/"/\\"/g')
printf 'window.__WHOGILTY_CONFIG__ = { API_HOST: "%s" };\n' "$escaped" > /usr/share/nginx/html/config.js
