#!/usr/bin/env bash

mtgcat mpv -d /dev/video10 --focus auto --method both --set --link --price --price-source local --unique --include-price-preview --format yaml -o cards-phone.yaml --preview-fps 10 --focus-min-sharpness 20 --vlm-min-sharpness 6 --max-card-count 1 --size 1920x1080 --pixel-format yuyv --preview 127.0.0.1:8090
