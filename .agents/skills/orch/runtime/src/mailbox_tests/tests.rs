//! Rows for a publication ask the mailbox refuses as a repeat.

use super::*;

#[test]
#[allow(
    clippy::disallowed_methods,
    reason = "the real lane-mail needs a fixture checkout and a retry wrapper"
)]
fn a_retry_inside_the_repeat_window_reads_the_first_asks_answer() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let git = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&root)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    assert!(git.status.success(), "{}", host::stderr_text(&git));
    let cli = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../mailbox/scripts/lane-mail")
        .canonicalize()
        .unwrap();
    std::fs::write(
        root.join("real-lane-mail"),
        cli.as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    let request = || {
        PublicationRequest::new(
            "KEN-1",
            "owner/repo",
            "refs/heads/ken-1",
            &"a".repeat(40),
            PublicationTransport::Branch,
        )
    };
    let answer = PublicationAnswer {
        binding: request(),
        unreadable: None,
        evidence: Some(SharedPublicationEvidence {
            scope: vec!["shared.rs".into()],
            ..SharedPublicationEvidence::default()
        }),
    };
    let answer_file = publication_file(&root, &answer).unwrap();
    std::fs::write(
        root.join("answer-path"),
        answer_file.path().as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    // The first try asks and is answered, and a lane read moves the
    // cursor past the answer; the retry asks the same text again.
    let script = root.join("lane-mail");
    crate::write_executable(
        &script,
        r#"#!/bin/sh
set -eu
unset GIT_DIR GIT_COMMON_DIR GIT_WORK_TREE GIT_INDEX_FILE ORCH_STATE_DIR
root=${0%/*}
mail=$(cat "$root/real-lane-mail")
if [ "$1" != ask ]; then exec "$mail" "$@"; fi
first=$("$mail" "$@")
printf '%s\n' "${first#id=}" > "$root/first"
"$mail" send --item KEN-1 --root "$root" --re "${first#id=}" --file "$(cat "$root/answer-path")" >/dev/null 2>&1
"$mail" inbox --item KEN-1 >/dev/null
status=0
"$mail" "$@" 2>"$root/retry" || status=$?
cat "$root/retry" >&2
exit "$status"
"#,
    );
    let mail = Mailbox::new(script);
    let evidence = mail
        .request_shared_publication(
            &root,
            &request(),
            Duration::ZERO,
            &agent_runtime::clock::SystemClock,
        )
        .unwrap();
    let first = std::fs::read_to_string(root.join("first")).unwrap();
    let retry = std::fs::read_to_string(root.join("retry")).unwrap();
    assert!(
        retry.contains(&format!("lane-mail: duplicate id={}", first.trim())),
        "{retry}"
    );
    assert_eq!(evidence.scope, ["shared.rs"]);
}

#[test]
fn an_ask_refusal_without_a_valid_duplicate_id_stays_unread() {
    let request = PublicationRequest::new(
        "KEN-1",
        "owner/repo",
        "refs/heads/ken-1",
        &"a".repeat(40),
        PublicationTransport::Branch,
    );
    for refusal in ["duplicate id=", "duplicate id=-ask", "lane-foreign=x"] {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("lane-mail");
        crate::write_executable(
            &script,
            format!(
                "#!/bin/sh\n[ \"$1\" = ask ] || exit 3\necho 'lane-mail: {refusal}' >&2\nexit 2\n"
            ),
        );
        let refused = Mailbox::new(script)
            .request_shared_publication(
                dir.path(),
                &request,
                Duration::ZERO,
                &agent_runtime::clock::SystemClock,
            )
            .unwrap_err();
        assert_eq!(refused.key(), "push-shared-evidence-unread", "{refusal}");
        assert!(refused.to_string().contains(refusal), "{refused}");
    }
}
