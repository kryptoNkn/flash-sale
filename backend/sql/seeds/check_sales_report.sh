#!/usr/bin/env bash
set -euo pipefail

report_file=backend/sql/sales_report.sql
seed_file=backend/sql/seeds/sales_report.sql
expected_file=backend/sql/seeds/sales_report.expected.csv

psql_command=(
    docker exec -i flashsale-postgres
    psql -X -U flashsale -d flashsale_report_demo
    -v ON_ERROR_STOP=1 --csv
)

run_report() {
    "${psql_command[@]}" \
        -v "from_at=$1" \
        -v "to_at=$2" \
        -v "min_sold_quantity=$3" \
        < "$report_file"
}

check_report() {
    local label="$1"
    local from_at="$2"
    local to_at="$3"
    local threshold="$4"
    local expected="$5"
    local actual

    actual=$(run_report "$from_at" "$to_at" "$threshold")

    if [[ "$actual" != "$expected" ]]; then
        printf 'FAIL: %s\nExpected:\n%s\nActual:\n%s\n' \
            "$label" "$expected" "$actual" >&2
        return 1
    fi

    printf 'PASS: %s\n' "$label"
}

check_rejected() {
    local label="$1"
    shift

    if run_report "$@" > /dev/null 2>&1; then
        printf 'FAIL: expected rejection: %s\n' "$label" >&2
        return 1
    fi

    printf 'PASS: rejected %s\n' "$label"
}

"${psql_command[@]}" < "$seed_file" > /dev/null

header='sale_id,sale_title,orders_count,sold_quantity,ordered_amount'
a='20000000-0000-0000-0000-000000000001,A Электроника'
b='20000000-0000-0000-0000-000000000002,B Книги'
c='20000000-0000-0000-0000-000000000003,C Без заказов'
d='20000000-0000-0000-0000-000000000004,D Без товаров'

zeros=$(printf '%s\n' \
    "$header" "$a,0,0,0" "$b,0,0,0" "$c,0,0,0" "$d,0,0,0")

check_report "all time" \
    '-infinity' 'infinity' 0 \
    "$(cat "$expected_file")"

check_report "inclusive start and exclusive end" \
    '2026-01-15T12:00:00Z' '2026-01-16T12:00:00Z' 0 \
    "$(printf '%s\n' \
        "$header" "$a,1,3,2500" "$b,0,0,0" "$c,0,0,0" "$d,0,0,0")"

check_report "order shared between sales" \
    '2026-01-16T12:00:00Z' '2026-01-17T12:00:00Z' 0 \
    "$(printf '%s\n' \
        "$header" "$a,1,1,1000" "$b,1,3,900" "$c,0,0,0" "$d,0,0,0")"

check_report "threshold includes equal value" \
    '2026-01-16T12:00:00Z' '2026-01-17T12:00:00Z' 3 \
    "$(printf '%s\n' "$header" "$b,1,3,900")"

check_report "all time threshold" \
    '-infinity' 'infinity' 5 \
    "$(printf '%s\n' "$header" "$b,2,5,1500")"

check_report "period without purchases preserves sales" \
    '2026-01-18T00:00:00Z' '2026-01-19T00:00:00Z' 0 \
    "$zeros"

check_report "positive threshold excludes zero sales" \
    '2026-01-18T00:00:00Z' '2026-01-19T00:00:00Z' 1 \
    "$header"

check_report "threshold above every total" \
    '-infinity' 'infinity' 6 \
    "$header"

check_rejected "equal period boundaries" \
    '2026-01-16T00:00:00Z' '2026-01-16T00:00:00Z' 0

check_rejected "reversed period" \
    '2026-01-17T00:00:00Z' '2026-01-16T00:00:00Z' 0

check_rejected "negative threshold" \
    '-infinity' 'infinity' -1

check_rejected "invalid timestamp" \
    'not-a-date' '2026-01-17T00:00:00Z' 0

printf 'All sales report checks passed\n'