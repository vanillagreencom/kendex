# Install lane gates

Use this workflow when wiring a [CI template](../references/wiring.md#the-ci-template) or setting up an existing classifier job. Read the [lane declaration and verdict rules](../references/wiring.md#per-lane-verdicts) before editing the workflow. In the default branch's `.github/ci-lanes.conf`, claim every input each lane reads, including the scripts it calls and the fixtures it uses.

## Map outputs and gates

A guards job with the classifier as its only prerequisite can skip on a proved render. Map `change_class` and `lanes_cause` directly from the classifier step. This job's gate reads no lane verdict.

```yaml
if: >-
  ${{ !cancelled() && (needs.changes.result != 'success' ||
  needs.changes.outputs.change_class != 'render' || needs.changes.outputs.lanes != 'false' ||
  needs.changes.outputs.lanes_cause != 'render') }}
```

Map the job's `lanes` output directly from the classifier. To narrow it with a Boolean step output, use `${{ steps.markdown.outputs.markdown_only == 'true' && 'false' || steps.classify.outputs.lanes }}`. Use the IDs and output names from your workflow.

Bind `LANE_VERDICTS` to the classifier's `lane_verdicts` output and forward it with `printf '%s\n' "$LANE_VERDICTS" >>"$GITHUB_OUTPUT"`. Map each `lane_<name>` job output from that step. The step can follow the forwarding line with this queue deferral block. Bind `QUEUE_ONLY` to the classifier's `queue_only` output and `EVENT` to `github.event_name`. Use literal lane names in the overrides.

```bash
printf '%s\n' "$LANE_VERDICTS" >>"$GITHUB_OUTPUT"
deferred=false
if [ "$EVENT" = pull_request ] && [ "$QUEUE_ONLY" = true ] && grep -q '^lane_[a-z0-9_-]*=false$' <<<"$LANE_VERDICTS"; then
  deferred=true
  echo 'lane_scan=false' >>"$GITHUB_OUTPUT"
fi
echo "queue_deferred=$deferred" >>"$GITHUB_OUTPUT"
```

For a repository-wide scan, map the narrowing flag, the classifier's `change_class` and the forwarding step's `queue_deferred` as job outputs. Use the status and verdict terms in this gate to retain the scan's Markdown merge-group and non-render exceptions.

Keep the scan's direct and indirect prerequisites available when the workflow publishes `lanes=false`. Except for the classifier, give each prerequisite a status-only `if: ${{ !cancelled() }}` or `if: ${{ always() }}` so the scan can run on a Markdown merge group whose ordinary lane gate is closed.

```yaml
if: >-
  ${{ !cancelled() && (needs.changes.result != 'success' ||
  (needs.changes.outputs.markdown_only == 'true' && github.event_name == 'merge_group') ||
  (needs.changes.outputs.markdown_only != 'true' && ((needs.changes.outputs.change_class != 'render' &&
  needs.changes.outputs.queue_deferred != 'true') || needs.changes.outputs.lane_scan != 'false'))) }}
```

## Add a Bash runner

Use this example when a job calls a checked-in Bash runner with `--lane NAME`. Claim the runner, the commands it dispatches and the fixture paths for that lane in `.github/ci-lanes.conf`.

```bash
#!/usr/bin/env bash
set -euo pipefail
lane_table=(
  "check-links:
    markdown-refs
  "
)
step_markdown_refs() {
  bash ./bin/check-links.sh
}
case ${1-} in
  --lane) run=$2 ;;
  *) exit 2 ;;
esac
for entry in "${lane_table[@]}"; do
  name=${entry%%:*}
  [ "$name" = "$run" ] || continue
  for member in ${entry#*:}; do
    case $member in
      @*|+host|+isolated) ;;
      *) "step_${member//-/_}" ;;
    esac
  done
done
```

To run the lane's fixture files too, replace the dispatch above with this block.

```bash
case ${1-} in
  --lane) run=$2 ;;
  *) exit 2 ;;
esac
for entry in "${lane_table[@]}"; do
  name=${entry%%:*}
  [ "$name" = "$run" ] || continue
  for member in ${entry#*:}; do
    case $member in
      @*|+host|+isolated|*.sh|*.py) ;;
      *) "step_${member//-/_}" ;;
    esac
  done
  [ -d "bin/fixtures/$name" ] || continue
  fixtures=$(find "bin/fixtures/$name" -mindepth 1 -maxdepth 1 -type f \( -name '*.sh' -o -name '*.py' \) | LC_ALL=C sort)
  while IFS= read -r fixture <&3; do
    case $fixture in
      *.sh) bash "$fixture" ;;
      *.py) python3 "$fixture" ;;
    esac
  done 3<<<"$fixtures"
done
```
