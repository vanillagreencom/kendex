# A whole-set store list maps to a live read that stops at 75 rows.
control_expect 'cache labels list: names the live command'
control_replace scripts/linear.sh 1 \
    '                projects | labels | initiatives) [[ "$cache_bounded" == true ]] || cache_args+=(--max) ;;' \
    '                projects | labels | initiatives) ;;'
