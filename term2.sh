#!/usr/bin/env bash

mtgcat mpv -d /dev/video0 --focus 30 --method both --set --link --price --price-source local --unique --include-price-preview --format yaml -o cards-buzz.yaml --preview-width 1920 --preview-fps 24 --focus-min-sharpness 40 --vlm-min-sharpness 10 --max-card-count 1 --size 2304x1536 --pixel-format yuyv --preview 127.0.0.1:8091
