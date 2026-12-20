#!/bin/sh
# yazi previewer: hand files HTLX knows how to describe, and print the metadata
# yazi needs to decide whether to render the file itself.
#
# In ~/.config/yazi/yazi.toml:
#
#   [[previewers]]
#   run   = 'htlx-yazi-preview "$1" text'
#   name  = "HTLX text"
#   mime  = "text/*"
#
#   [[previewers]]
#   run   = 'htlx-yazi-preview "$1" markdown'
#   name  = "HTLX markdown"
#   mime  = "text/markdown"
#
#   [[previewers]]
#   run   = 'htlx-yazi-preview "$1" pdf'
#   name  = "HTLX pdf"
#   mime  = "application/pdf"
#
# The third argument is what yazi expects: `text` prints the file, anything
# else prints a description so yazi can pick a renderer it has.
set -eu

file=${1:?usage: htlx-yazi-preview <file> [text|markdown|pdf]}
mode=${2:-text}

case "$mode" in
    text|markdown)
        # Markdown previewed as text reads better than raw syntax in a pane.
        htlx preview --json "$file" >/dev/null 2>&1 || true
        cat "$file"
        ;;
    pdf)
        # yazi renders PDFs itself through its own rasteriser; give it the page
        # count so the pane can say something useful.
        pages=$(pdfinfo "$file" 2>/dev/null | awk '/^Pages:/ {print $2}')
        echo "PDF — ${pages:-?} page(s)"
        ;;
    *)
        htlx preview --json "$file"
        ;;
esac
