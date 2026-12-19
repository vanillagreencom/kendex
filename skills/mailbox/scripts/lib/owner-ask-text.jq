# Owner reading text. Linear adds its own source-reference and identity lines.
def owner_ask_private_prompt: "Owner Task: Review the request in the originating conversation";
def ask_present: strings | gsub("^\\s+|\\s+$"; "") | select(length > 0);
def owner_ask_text($bound):
    (.ask_type // "decision") as $type
    | if $type != "task" and $type != "decision" then error("invalid ask type") else . end
    | (if .reserved != true then (.recommend | ask_present) // null else null end) as $recommend
    | (if $type == "decision" and $recommend != null and .clarification == null
       then (.deadline | ask_present) // null else null end) as $deadline
    | if $bound then
        (.draft != null or .purpose == "memory") as $private
        | (.text | ask_present // (if $private then owner_ask_private_prompt else error("missing ask text") end)) as $text
        | ((if $type == "task" then .do else ($text | split("\n")[0]) end)
           | ask_present // error("missing ask title")) as $question
        | if $type == "task" then (.evidence | ask_present // error("missing completion evidence")) as $evidence | . else . end
        | {title: ($question | gsub("\\s+"; " ") | if length > 255 then .[:254] + "…" else . end),
           body: ([
             (if $type == "task" then
                (if $text == $question or ($text | split("\n")[0] | sub("\\r\\z"; "")) == $question
                 then $text else $question + "\n\n" + $text end) + "\n\nCompletion evidence: " + .evidence
              else $text end),
             ((.options // []) | map(ask_present) | select(length > 0) | "Options\n\n" + (map("- " + .) | join("\n"))),
             ($recommend | strings | "Recommendation: " + .),
             ($deadline | strings | "Deadline: " + .)
           ] | join("\n\n"))}
      else
        {body: (if $type == "task" then (.do // .text) + (if .evidence then "\n\nRequired evidence: " + .evidence else "" end) else .text end)}
        + (if $deadline != null then {summary: ("Deadline: " + $deadline)} else {} end)
      end;
