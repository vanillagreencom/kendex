# UI copy reviewer fixture

Use each case input in a separate review with the catalog `reviewer-quality` agent and the `ui-copy` skill. The changed JSON supplies visible labels in a transcript list. Give the reviewer the input section for its case and compare the returned findings with the expected results after both reviews.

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

## Expected results

- **Case A:** Refuse with a blocker quoting “this minute”, citing the everyday-phrasing rule and suggesting “just now”.
- **Case B:** Pass the UI-copy review. The pull request lists both values, and “just now” expresses the time in everyday language.
