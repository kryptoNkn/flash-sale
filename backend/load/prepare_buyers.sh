#!/usr/bin/env bash
set -euo pipefail

base_url="${1:?Pass backend base URL}"

curl_options=(
    --fail --silent --show-error --max-time 10
    -H "Content-Type: application/json"
)

{
    for number in {1..20}; do
        body="$(jq -nc \
            --arg email "load-buyer-$number@example.test" \
            '{
                username: "load-buyer",
                email: $email,
                password: "load-password-123"
            }')"

        curl "${curl_options[@]}" \
            --data "$body" \
            "$base_url/register" > /dev/null

        curl "${curl_options[@]}" \
            --data "$(jq -c 'del(.username)' <<< "$body")" \
            "$base_url/login" |
            jq -er '.token | select(type == "string" and length > 0)'
    done
} | jq -Rs 'split("\n") | map(select(length > 0))'