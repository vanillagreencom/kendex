# Owner reading text. Linear adds its own source-reference and identity lines.
def owner_ask_private_prompt: "Owner Task: Review the request in the originating conversation";
def ask_present: strings | gsub("^\\s+|\\s+$"; "") | select(length > 0);
def first_ask_sentence:
    contains("`") as $has_code
    | gsub("\\[(?<label>(?:\\\\.|[^\\[\\]\\\\])*)\\]\\((?:\\\\.|[^()\\\\]|\\([^()]*\\))*\\)"; .label)
    | if $has_code then . else
        gsub("(?<![\\w\\\\*])\\*\\*(?![\\s*])(?<text>[^*\\r\\n]+?)(?<![\\s\\\\])\\*\\*(?![\\w*])"; .text)
        | gsub("(?<![\\w\\\\])__(?![\\s_])(?<text>[^_\\r\\n]+?)(?<![\\s\\\\])__(?!\\w)"; .text)
      end
    | gsub("\\\\(?<bracket>\\[|\\])"; .bracket)
    | gsub("\\s+"; " ") | ask_present
    | (capture("^(?<sentence>.*?[.!?][\"'”’)]*(?= |$))").sentence // .);
def fit_ask_title:
    gsub("\\s+"; " ")
    | if length > 255 then
        .[:254] as $prefix
        | (if .[254:255] == " " then $prefix else ($prefix | sub(" [^ ]*$"; "")) end) + "…"
      else . end;
# The projection supplies the decision before private recommendation values are removed.
def owner_ask_default_stands:
    (.ask_type // "decision") == "decision" and .reserved != true and .clarification == null
    and (if has("default_stands_at_deadline") then .default_stands_at_deadline == true
         else (.recommend | ask_present // null) != null end);
def owner_ask_text($bound):
    (.ask_type // "decision") as $type
    | if $type != "task" and $type != "decision" then error("invalid ask type") else . end
    | (.draft != null or .send_approval == true) as $send_approval
    | (if .reserved != true and ($send_approval | not) then (.recommend | ask_present) // null else null end) as $recommend
    | (if owner_ask_default_stands then
         (.deadline | ask_present | "Deadline: " + . + (if $send_approval then
           ". If you do not answer by then, the message will not be sent."
         else ". If you do not answer by then, the recommended answer stands." end)) // null
       else null end) as $deadline_text
    | if $bound then
        ($send_approval or .purpose == "memory") as $private
        | (.text | ask_present // (if $private then owner_ask_private_prompt else error("missing ask text") end)) as $text
        | ((.do | ask_present) // ($text | first_ask_sentence) // error("missing ask title")) as $question
        | if $type == "task" then (.evidence | ask_present // error("missing completion evidence")) as $evidence | . else . end
        | {title: ($question | fit_ask_title),
           body: ([
             (if $type == "task" then
                (if $text == $question or ($text | split("\n")[0] | sub("\\r\\z"; "")) == $question
                 then $text else $question + "\n\n" + $text end) + "\n\nCompletion evidence: " + .evidence
              else $text end),
             (.picture_markdown // [])[],
             ((.options // []) | map(ask_present) | select(length > 0) | "Options\n\n" + (map("- " + .) | join("\n"))),
             ($recommend | strings | "Recommendation: " + .),
             ($deadline_text | strings)
           ] | join("\n\n"))}
      else
        {body: (if $type == "task" then (.do // .text) + (if .evidence then "\n\nRequired evidence: " + .evidence else "" end) else .text end)}
        + (if $deadline_text != null then {summary: $deadline_text} else {} end)
      end;
