# Without the opening check an unexplained authored body files.
control_expect "a create opening with a **Source**: line exits nonzero"
control_expect "a create whose first non-empty line is Reached by: exits nonzero"
control_replace scripts/lib/issue-validation.sh 1 \
	'		  elif ($opening == null or ($opening.story | opening_value | not) or ($opening.why | opening_value | not)) then' \
	'		  elif $opening == null then empty elif ($opening.story | opening_value | not) or ($opening.why | opening_value | not) then'

# Advisory, not refusal. Refusing on any advisory stops a body the filing bar
# only advises on from being written.
control_expect "a create with a 501-character **Symptom**: line is written"
control_replace scripts/lib/issue-validation.sh 1 \
	'	[[ $verdict != "{"* ]]' \
	'	[[ -z $verdict ]]'

# The verdict must stop invalid post-merge triggers and deadlines before a
# write. The suite runs these four refusal rows first to expose a bypass early.
control_expect "update refuses merge with set at merge"
control_expect "create refuses that row exists with 2026-11-17T08:00:00Z"
control_expect "update refuses that row exists with 2026-11-17T08:00:00Z"
control_expect "bulk-update refuses that row exists with 2026-11-17T08:00:00Z"
control_replace scripts/lib/issue-validation.sh 1 \
	'	[[ $verdict != "{"* ]]' \
	'	true'

# Without the refusal an issue with a code-shaped word in the opening is saved.
control_expect "opening detail relative-path exits nonzero"
control_expect "opening detail story-continuation exits nonzero"
control_expect "opening detail why-continuation exits nonzero"
control_expect "create with a path in the opening refuses before any API call"
control_replace scripts/lib/issue-validation.sh 1 \
	'		  elif $code != null then' \
	'		  elif false then'
