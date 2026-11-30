# Restore the rule: any issue with a parent expects Done. A
# decomposition child run as the managed top-level session then fails on its
# In Review state, which is exactly the pre-merge state it is meant to hold.
control_expect "case2 parented root In Review"
control_replace scripts/lib/issue-validation.sh 1 \
    '	local role="${5:-session-root}"' \
    '	local role="${5:-session-root}"; if [[ -n "$parent_id" && "$role" == session-root ]]; then role=bundle-child; fi'
