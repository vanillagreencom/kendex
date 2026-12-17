//! Codex's documented app-server model/list RPC. No model turn or account probe.
//! https://developers.openai.com/codex/app-server#models
use super::evidence::{AvailableModel, ModelListEvidence, RuntimeContext};
use crate::process::{Hardened, INTERACTIVE_TIMEOUT};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;

const SOURCE: &str = "codex:model/list";
/// Collect on the actual launch host under its admitted account environment.
/// The caller supplies the active provider because model/list has no provider field.
pub fn collect(context: &RuntimeContext, cwd: &Path) -> ModelListEvidence {
    let provider = match context
        .current_provider
        .as_ref()
        .or_else(|| (context.providers.len() == 1).then(|| &context.providers[0]))
    {
        Some(provider) if context.providers.contains(provider) => provider.clone(),
        _ => {
            return failed(
                "native model list requires the admitted active provider identity".into(),
            );
        }
    };
    match collect_models(Hardened::codex_app_server(cwd), Some(provider)) {
        Ok(catalog) => catalog.evidence(context),
        Err(cause) => failed(cause),
    }
}

/// The explicit-launch caller starts the server in the prepared credential
/// environment, directly or through a stdio relay. Resolve the active
/// provider on the same server that supplies model/list.
pub fn collect_launch(context: &mut RuntimeContext, program: &Path, cwd: &Path, words: &[String]) {
    context.models = match collect_models(Hardened::codex_app_server_at(program, cwd, words), None)
    {
        Ok(catalog) => {
            context.providers = vec![catalog.provider.clone()];
            context.current_provider = Some(catalog.provider.clone());
            catalog.evidence(context)
        }
        Err(cause) => failed(cause),
    };
}

fn failed(cause: String) -> ModelListEvidence {
    ModelListEvidence::Failed {
        source: SOURCE.into(),
        cause,
    }
}

fn collect_models(server: Hardened, provider: Option<String>) -> Result<Catalog, String> {
    let output = server
        .timeout(INTERACTIVE_TIMEOUT)
        .max_output(crate::registry::MAX_RESPONSE_BYTES)
        .exchange(move |stdout, stdin| {
            // Return the protocol failure as data so the runner can finish
            // collecting the child exit and its independent stderr pipe.
            let reading = exchange(BufReader::new(stdout), stdin, provider.as_deref())
                .map_err(|error| error.to_string());
            serde_json::to_vec(&reading).map_err(io::Error::other)
        });
    let output = output.map_err(|error| error.to_string())?;
    if !output.status.success() {
        // A relay or startup hook can write anything to stderr. Translate
        // known tool failures without saving its possibly private output.
        let stderr = String::from_utf8_lossy(&output.stderr);
        let cause = [
            ("Permission denied", "permission denied"),
            (
                "Host key verification failed",
                "SSH host key verification failed",
            ),
            (
                "Could not resolve hostname",
                "SSH host name could not be resolved",
            ),
            ("Connection refused", "connection refused"),
            ("Connection timed out", "connection timed out"),
        ]
        .into_iter()
        .find_map(|(reported, cause)| stderr.contains(reported).then_some(cause))
        .unwrap_or("no usable inventory");
        return Err(format!(
            "app-server or relay exited {}: {cause}",
            output.status
        ));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|_| "invalid normalized model list".to_owned())?
}

fn complete(context: &RuntimeContext, models: Vec<AvailableModel>) -> ModelListEvidence {
    ModelListEvidence::Complete {
        source: SOURCE.into(),
        account: context.account.clone(),
        host: context.host.clone(),
        models,
    }
}

#[derive(Serialize, Deserialize)]
struct Catalog {
    provider: String,
    models: Option<Vec<AvailableModel>>,
}

impl Catalog {
    fn evidence(self, context: &RuntimeContext) -> ModelListEvidence {
        match self.models {
            Some(models) => complete(context, models),
            None => failed(
                "Codex cannot verify the served model list for its configured provider".into(),
            ),
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeModel {
    model: String,
    is_default: bool,
    #[serde(default)]
    hidden: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    data: Vec<NativeModel>,
    next_cursor: Option<String>,
}
fn send(writer: &mut impl Write, value: Value) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, &value)?;
    writer.write_all(b"\n")?;
    writer.flush()
}
fn response(reader: &mut impl BufRead, id: u64, remaining: &mut usize) -> io::Result<Value> {
    loop {
        let mut line = String::new();
        // Use the registry's existing external JSON budget across the complete discovery.
        let read = reader.take(*remaining as u64 + 1).read_line(&mut line)?;
        if read == 0 {
            return Err(io::Error::other(
                "app-server exited before completing discovery",
            ));
        }
        *remaining = remaining
            .checked_sub(read)
            .ok_or_else(|| io::Error::other("model discovery exceeds the external JSON budget"))?;
        let value: Value = serde_json::from_str(&line)?;
        if value.get("id") == Some(&json!(id)) {
            if let Some(error) = value.get("error") {
                let detail = error["code"].as_i64().map_or_else(
                    || "missing error code".to_owned(),
                    |code| format!("code={code}"),
                );
                return Err(io::Error::other(format!("model RPC error: {detail}")));
            }
            return value
                .get("result")
                .cloned()
                .ok_or_else(|| io::Error::other("model RPC response has no result"));
        }
        if value.get("id").is_some() {
            return Err(io::Error::other("unexpected model RPC request or response"));
        }
        if value.get("method").and_then(Value::as_str).is_none() {
            return Err(io::Error::other("malformed model RPC notification"));
        }
    }
}
fn exchange(
    mut reader: impl BufRead,
    mut writer: impl Write,
    provider: Option<&str>,
) -> io::Result<Catalog> {
    let mut remaining = crate::registry::MAX_RESPONSE_BYTES;
    send(
        &mut writer,
        json!({"id":0,"method":"initialize","params":{"clientInfo":{"name":"kendex","title":"kendex model discovery","version":env!("CARGO_PKG_VERSION")}}}),
    )?;
    response(&mut reader, 0, &mut remaining)?;
    send(&mut writer, json!({"method":"initialized","params":{}}))?;
    let mut cursor: Option<String> = None;
    let mut seen = BTreeSet::new();
    let mut models = Vec::new();
    let prepared = provider.is_none();
    let (provider, mut id) = match provider {
        Some(provider) => (provider.to_owned(), 1_u64),
        None => {
            send(
                &mut writer,
                json!({"id":1,"method":"modelProvider/list","params":{}}),
            )?;
            let reply = response(&mut reader, 1, &mut remaining)?;
            // modelProvider/list reports the effective selection including
            // profiles and managed requirements.
            // https://github.com/openai/codex/blob/rust-v0.177.4/codex-rs/app-server/README.md#model-provider-configuration
            let provider = reply["defaultProviderId"]
                .as_str()
                .filter(|id| {
                    !id.is_empty()
                        && !id.contains('/')
                        && !id.chars().any(|c| c.is_whitespace() || c.is_control())
                })
                .ok_or_else(|| io::Error::other("modelProvider/list has no selected provider"))?;
            let configured = reply["providers"]
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["id"].as_str() == Some(provider)));
            // A gateway can return the bundled picker even when its own
            // account catalog was unread. The RPC exposes no row provenance.
            if provider != "openai"
                || configured.is_some_and(|row| {
                    !row["baseUrl"].is_null()
                        || row["settings"]["type"]
                            .as_str()
                            .is_some_and(|kind| kind != "openai")
                })
            {
                return Ok(Catalog {
                    provider: provider.to_owned(),
                    models: None,
                });
            }
            (provider.to_owned(), 2_u64)
        }
    };
    loop {
        let mut params = json!({"cursor":cursor,"includeHidden":false});
        if prepared {
            params["modelProvider"] = json!(provider);
        }
        send(
            &mut writer,
            json!({"id":id,"method":"model/list","params":params}),
        )?;
        let value = response(&mut reader, id, &mut remaining)?;
        // nextCursor must be present. Missing pagination evidence is not complete.
        if value.get("nextCursor").is_none() {
            return Err(io::Error::other(
                "model list response has no pagination evidence",
            ));
        }
        let page: Page = serde_json::from_value(value)
            .map_err(|_| io::Error::other("malformed model list page"))?;
        for model in page.data {
            super::ModelRequest::parse(&format!("{provider}/{}", model.model))
                .map_err(|_| io::Error::other("model list has an invalid model ID"))?;
            models.push(AvailableModel {
                provider: provider.clone(),
                id: model.model,
                native_selector: None,
                allowed: !model.hidden,
                chat: true,
                is_default: model.is_default,
            });
        }
        match page.next_cursor {
            None => break,
            Some(next) => {
                if next.is_empty() || !seen.insert(next.clone()) {
                    return Err(io::Error::other(
                        "model list repeated or empty pagination cursor",
                    ));
                }
                cursor = Some(next);
            }
        }
        id = id
            .checked_add(1)
            .ok_or_else(|| io::Error::other("model RPC id overflow"))?;
    }
    // Drop the writer here: EOF shuts down the short-lived native server.
    Ok(Catalog {
        provider,
        models: Some(models),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn initialization_pagination_and_hidden_policy() {
        let peer = concat!(
            "{\"id\":0,\"result\":{}}\n",
            "{\"id\":1,\"result\":{\"data\":[{\"model\":\"gpt-6-sol\",\"isDefault\":true}],\"nextCursor\":\"page-2\"}}\n",
            "{\"id\":2,\"result\":{\"data\":[{\"model\":\"gpt-7-sol\",\"isDefault\":false,\"hidden\":true}],\"nextCursor\":null}}\n"
        );
        let mut written = Vec::new();
        let models = exchange(io::Cursor::new(peer), &mut written, Some("openai"))
            .unwrap()
            .models
            .unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "gpt-6-sol");
        assert!(models[0].is_default);
        assert!(!models[1].allowed);
        let requests: Vec<Value> = String::from_utf8(written)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            requests
                .iter()
                .map(|r| r["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["initialize", "initialized", "model/list", "model/list"]
        );
        assert_eq!(requests[3]["params"]["cursor"], "page-2");
    }
    #[test]
    fn failures_never_report_partial_discovery() {
        let initialize = ["initialize"].as_slice();
        let first_page = ["initialize", "initialized", "model/list"].as_slice();
        let second_page = ["initialize", "initialized", "model/list", "model/list"].as_slice();
        for (peer, expected_methods) in [
            ("", initialize),
            ("invalid\n", initialize),
            ("{\"id\":0,\"error\":{\"code\":-1}}\n", initialize),
            (
                "{\"id\":0,\"result\":{}}\n{\"id\":1,\"result\":{\"data\":[]}}\n",
                first_page,
            ),
            (
                "{\"id\":0,\"result\":{}}\n{\"id\":1,\"result\":{\"data\":[],\"nextCursor\":\"next\"}}\n",
                second_page,
            ),
            (
                "{\"id\":0,\"result\":{}}\n{\"id\":1,\"result\":{\"data\":[],\"nextCursor\":\"next\"}}\n{\"id\":2,\"result\":{\"data\":[],\"nextCursor\":\"next\"}}\n",
                second_page,
            ),
        ] {
            let mut written = Vec::new();
            assert!(
                exchange(io::Cursor::new(peer), &mut written, Some("openai")).is_err(),
                "{peer}"
            );
            // An accepted error must not pass by failing at a later EOF.
            let requests: Vec<Value> = String::from_utf8(written)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(
                requests
                    .iter()
                    .map(|r| r["method"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                expected_methods,
                "{peer}"
            );
        }
    }
}
