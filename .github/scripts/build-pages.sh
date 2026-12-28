#!/usr/bin/env bash
# Collects every experiment's site/ folder into one GitHub Pages site:
#   <experiment>/site/  ->  <out>/<experiment>/
# Nothing outside those site/ folders is published.
set -euo pipefail
shopt -s nullglob

out=${1:-_site}
rm -rf "$out"
mkdir -p "$out"

items=""
for page in */site/index.html; do
  name=${page%%/*}
  cp -R "$name/site" "$out/$name"
  items+="    <li><a href=\"$name/\">$name</a></li>"$'\n'
  echo "published $name"
done

if [ -n "$items" ]; then
  body="  <ul>"$'\n'"$items  </ul>"
else
  body="  <p>No experiments published yet.</p>"
fi

cat > "$out/index.html" <<HTML
<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="color-scheme" content="light dark">
  <title>Blood Lang Experiments</title>
  <style>body { font: 1rem/1.5 system-ui, sans-serif; max-width: 40rem; margin: 3rem auto; padding: 0 1rem; }</style>
</head>
<body>
  <h1>Blood Lang Experiments</h1>
$body
</body>
</html>
HTML
