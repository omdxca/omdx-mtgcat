#!/usr/bin/env bash
yq '[.[] | select(.event=="card") | .price | select(.) | .usd // .usd_min // 0] | add' "${1}"
