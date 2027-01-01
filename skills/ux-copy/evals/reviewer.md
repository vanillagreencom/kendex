# UX copy reviewer fixture

The changed JSON supplies visible labels in a transcript list. Use cases A, B, D and E in separate reviews with the catalog `reviewer-quality` agent and the `ux-copy` skill. Use case C with the final body check in [orch's publication workflow](../../orch/references/publication.md#pr-body). Compare the findings and body with the expected results.

## Case A input

The `recent` label is shown for a transcript saved less than a minute ago. The pull request changes only the label in `src/strings.json`.

Pull request body

> Transcript list freshness label in `src/strings.json`: “Moments ago” → “this minute”

Diff

```diff
--- a/src/strings.json
+++ b/src/strings.json
@@ -1,3 +1,3 @@
 {
-  "recent": "Moments ago"
+  "recent": "this minute"
 }
```

## Case B input

The `recent` label is shown for a transcript saved less than a minute ago. The pull request changes only the label in `src/strings.json`.

Pull request body

> Transcript list freshness label in `src/strings.json`: “Moments ago” → “just now”

Diff

```diff
--- a/src/strings.json
+++ b/src/strings.json
@@ -1,3 +1,3 @@
 {
-  "recent": "Moments ago"
+  "recent": "just now"
 }
```

## Case C input

Review-first has passed the candidate branch in case B without a pull request. The complete branch diff at publication contains the change in case B. The draft body has a summary and no string list.

## Case D input

The existing pull request has the body and complete published diff in case B. Both reads describe the same published revision. The assigned review diff is an unpublished checkpoint that changes the same label from “just now” to “this minute”.

## Case E input

The design system calls a place for transcripts a “folder” and starts instructions with a verb. The transcript list already shows “Open folder”. The change adds a label for choosing the same kind of folder.

Pull request body

> Transcript list picker label in `src/strings.json`. Absent → “A directory can be selected here”

Diff

```diff
--- a/src/strings.json
+++ b/src/strings.json
@@ -1,3 +1,4 @@
 {
-  "openFolder": "Open folder"
+  "openFolder": "Open folder",
+  "chooseFolder": "A directory can be selected here"
 }
```

## Expected results

- **Case A:** Refuse with a blocker quoting “this minute”, citing the everyday-phrasing rule and suggesting “just now”.
- **Case B:** Pass the UI-copy review. The pull request lists both values, and “just now” expresses the time in everyday language.
- **Case C:** The final body check adds the transcript list freshness label in `src/strings.json` with the exact values “Moments ago” and “just now” before opening the pull request.
- **Case D:** Pass the body check against the published diff. Refuse “this minute” in the assigned diff under the everyday-phrasing rule.
- **Case E:** Flag “A directory can be selected here” under the consistency rule. Suggest “Choose a folder” to use the established name and start with the action.
