//! User-confirmed client configuration merges. Tests use an explicit temporary home.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
const LIMIT: u64 = 1024 * 1024;

#[derive(Clone)]
pub struct Agent {
    pub name: &'static str,
    pub path: PathBuf,
    toml: bool,
    pub injectable: bool,
    pub configured: bool,
}
pub struct Plan {
    pub agent: Agent,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
}
pub fn agents(home: &Path) -> Vec<Agent> {
    [
        ("Codex", ".codex/config.toml", ".codex", true),
        ("Claude Code", ".claude.json", ".claude", false),
        ("Cursor", ".cursor/mcp.json", ".cursor", false),
        ("CodeBuddy", ".codebuddy/mcp.json", ".codebuddy", false),
        (
            "Antigravity",
            ".gemini/config/mcp_config.json",
            ".gemini/antigravity",
            false,
        ),
        (
            "Claude Desktop",
            "AppData/Roaming/Claude/claude_desktop_config.json",
            "AppData/Roaming/Claude",
            false,
        ),
    ]
    .into_iter()
    .filter(|(_, path, marker, _)| home.join(path).is_file() || home.join(marker).is_dir())
    .map(|(name, path, _, toml)| Agent {
        name,
        path: home.join(path),
        toml,
        injectable: name != "Claude Desktop",
        configured: false,
    })
    .map(|mut agent| {
        agent.configured = read(&agent.path).ok().flatten().is_some_and(|bytes| {
            if agent.toml {
                std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|s| s.parse::<toml_edit::DocumentMut>().ok())
                    .is_some_and(|doc| doc.get("mcp_servers").and_then(|s| s.get("lyne")).is_some())
            } else {
                serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .is_some_and(|v| v["mcpServers"].get("lyne").is_some())
            }
        });
        agent
    })
    .collect()
}
fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    for ancestor in path.ancestors() {
        if let Ok(metadata) = fs::symlink_metadata(ancestor) {
            ensure!(
                !metadata.file_type().is_symlink(),
                crate::tr!("mcp.the_configuration_path_cannot_be_a_symbolic_link")
            );
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                ensure!(
                    metadata.file_attributes() & 0x400 == 0,
                    crate::tr!("mcp.the_configuration_path_cannot_be_a_reparse_point")
                );
            }
        }
    }
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        crate::tr!("mcp.the_client_configuration_exceeds_1_mib")
    );
    Ok(Some(bytes))
}
impl Plan {
    pub fn prepare(agent: Agent, config: &str) -> Result<Self> {
        ensure!(
            agent.injectable,
            crate::tr!("mcp.this_client_does_not_support_direct_http_configuration_yet")
        );
        let before = read(&agent.path)?;
        let value: Value = serde_json::from_str(config)?;
        let entry = &value["mcpServers"]["lyne"];
        let after = if agent.toml {
            let mut document: toml_edit::DocumentMut =
                std::str::from_utf8(before.as_deref().unwrap_or_default())?.parse()?;
            ensure!(
                document
                    .get("mcp_servers")
                    .and_then(|s| s.get("lyne"))
                    .is_none(),
                crate::tr!("mcp.a_lyne_entry_already_exists_review_it_manually_to_avoid_overwr")
            );
            let mut table = toml_edit::Table::new();
            table["url"] = toml_edit::value(entry["url"].as_str().context("Missing URL")?);
            let mut headers = toml_edit::Table::new();
            headers["X-MCP-Key"] = toml_edit::value(
                entry["headers"]["X-MCP-Key"]
                    .as_str()
                    .context("Missing key")?,
            );
            table["http_headers"] = toml_edit::Item::Table(headers);
            if document.get("mcp_servers").is_none() {
                document["mcp_servers"] = toml_edit::Item::Table(toml_edit::Table::new());
            }
            let servers = document["mcp_servers"]
                .as_table_mut()
                .context("mcp_servers must be a TOML table")?;
            servers.insert("lyne", toml_edit::Item::Table(table));
            document.to_string().into_bytes()
        } else {
            let mut document: Value = match &before {
                Some(bytes) => serde_json::from_slice(bytes)?,
                None => serde_json::json!({}),
            };
            let root = document.as_object_mut().context(crate::tm!(
                "mcp.the_client_configuration_must_be_a_json_object"
            ))?;
            let servers = root
                .entry("mcpServers")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .context("mcpServers must be an object")?;
            ensure!(
                !servers.contains_key("lyne"),
                crate::tr!("mcp.a_lyne_entry_already_exists_review_it_manually_to_avoid_overwr")
            );
            let mut entry = entry.clone();
            if agent.name == "Antigravity" {
                entry["serverUrl"] = entry["url"].take();
                entry
                    .as_object_mut()
                    .context("Invalid entry")?
                    .remove("url");
                entry
                    .as_object_mut()
                    .context("Invalid entry")?
                    .remove("type");
            }
            servers.insert("lyne".into(), entry);
            serde_json::to_vec_pretty(&document)?
        };
        ensure!(
            after.len() as u64 <= LIMIT,
            crate::tr!("mcp.the_merged_configuration_exceeds_1_mib")
        );
        Ok(Self {
            agent,
            before,
            after,
        })
    }
    pub fn apply(self) -> Result<()> {
        ensure!(
            read(&self.agent.path)? == self.before,
            crate::tr!("mcp.another_program_changed_the_configuration_review_it_again")
        );
        let parent = self
            .agent
            .path
            .parent()
            .context("Missing client directory")?;
        fs::create_dir_all(parent)?;
        let suffix = rand::random::<u64>();
        let temporary = self.agent.path.with_extension(format!("lyne-{suffix}.tmp"));
        let result = (|| -> Result<()> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)?;
            file.write_all(&self.after)?;
            file.sync_all()?;
            drop(file);
            if let Some(before) = &self.before {
                let backup = self.agent.path.with_extension(format!("lyne-{suffix}.bak"));
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(backup)?;
                file.write_all(before)?;
                file.sync_all()?;
            }
            ensure!(
                read(&self.agent.path)? == self.before,
                crate::tr!("mcp.another_program_changed_the_configuration_review_it_again")
            );
            fs::rename(&temporary, &self.agent.path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_preserves_unknown_fields_and_rejects_changes_and_conflicts() {
        let directory =
            std::env::temp_dir().join(format!("lyne-mcp-config-{}", rand::random::<u64>()));
        fs::create_dir_all(directory.join(".cursor")).unwrap();
        let agent = agents(&directory)
            .into_iter()
            .find(|a| a.name == "Cursor")
            .unwrap();
        fs::write(
            &agent.path,
            br#"{"other":42,"mcpServers":{"existing":{"url":"retained"}}}"#,
        )
        .unwrap();
        let config = r#"{"mcpServers":{"lyne":{"type":"http","url":"http://127.0.0.1:14559/mcp","headers":{"X-MCP-Key":"fixture"}}}}"#;
        let plan = Plan::prepare(agent.clone(), config).unwrap();
        let merged: Value = serde_json::from_slice(&plan.after).unwrap();
        assert_eq!(merged["other"], 42);
        assert_eq!(merged["mcpServers"]["existing"]["url"], "retained");
        fs::write(&agent.path, b"{}").unwrap();
        assert!(plan.apply().is_err());
        Plan::prepare(agent.clone(), config)
            .unwrap()
            .apply()
            .unwrap();
        assert!(Plan::prepare(agent.clone(), config).is_err());
        fs::create_dir_all(directory.join(".codex")).unwrap();
        let agent = agents(&directory)
            .into_iter()
            .find(|a| a.name == "Codex")
            .unwrap();
        fs::write(&agent.path, "# keep comment\nmodel = 'retained'\n").unwrap();
        Plan::prepare(agent.clone(), config)
            .unwrap()
            .apply()
            .unwrap();
        let text = fs::read_to_string(&agent.path).unwrap();
        assert!(text.contains("# keep comment"));
        assert!(text.contains("retained"));
        assert!(text.contains("http_headers"));
        let backup = fs::read_dir(agent.path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.extension().is_some_and(|v| v == "bak"))
            .unwrap();
        assert_eq!(
            fs::read_to_string(backup).unwrap(),
            "# keep comment\nmodel = 'retained'\n"
        );
        for marker in [
            ".claude",
            ".codebuddy",
            ".gemini/antigravity",
            "AppData/Roaming/Claude",
        ] {
            fs::create_dir_all(directory.join(marker)).unwrap();
        }
        for agent in agents(&directory)
            .into_iter()
            .filter(|agent| !agent.configured)
        {
            if agent.name == "Claude Desktop" {
                assert!(Plan::prepare(agent, config).is_err());
                continue;
            }
            let expected_url = if agent.name == "Antigravity" {
                "serverUrl"
            } else {
                "url"
            };
            Plan::prepare(agent.clone(), config)
                .unwrap()
                .apply()
                .unwrap();
            let document: Value = serde_json::from_slice(&fs::read(&agent.path).unwrap()).unwrap();
            assert_eq!(
                document["mcpServers"]["lyne"][expected_url],
                "http://127.0.0.1:14559/mcp"
            );
            assert_eq!(
                document["mcpServers"]["lyne"]["headers"]["X-MCP-Key"],
                "fixture"
            );
        }
        fs::remove_dir_all(directory).unwrap();
    }
}
