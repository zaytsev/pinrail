//! Goose: what each of its plugin hooks reports about its session.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::agent::{
    Agent, Env, PASTE_AND_ENTER, StartPlan, StartRequest, SubmitPlan, resumable_id, spec,
};
use crate::hooks::{
    HookEvent, HookReport, StartSource, TurnEnd, WaitKind, common, start_source, summary, text,
};
use crate::integration::{HookEntry, Integration, Kind, Layout};
use crate::registry::AgentSpec;

pub struct Goose;

fn goose_path_root(env: Env) -> Option<PathBuf> {
    env("GOOSE_PATH_ROOT")
        .filter(|root| !root.trim().is_empty())
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
}

fn config_folder(home: &Path, env: Env) -> PathBuf {
    if let Some(root) = goose_path_root(env) {
        return root.join("config");
    }
    if cfg!(windows) {
        let appdata = env("APPDATA")
            .filter(|path| !path.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        return appdata.join("Block").join("goose").join("config");
    }
    if let Some(config) = env("XDG_CONFIG_HOME").filter(|path| !path.trim().is_empty()) {
        return PathBuf::from(config).join("goose");
    }
    home.join(".config").join("goose")
}

fn plugin_hooks_path(home: &Path, env: Env) -> PathBuf {
    let plugins = match goose_path_root(env) {
        Some(root) => root.join(".agents").join("plugins"),
        None => home.join(".agents").join("plugins"),
    };
    plugins.join("pinrail").join("hooks").join("hooks.json")
}

impl Agent for Goose {
    fn spec(&self) -> &'static AgentSpec {
        spec("goose")
    }

    fn config_folder(&self, home: &Path, env: Env) -> Option<PathBuf> {
        Some(config_folder(home, env))
    }

    fn skill_path(&self, home: &Path, env: Env) -> Option<PathBuf> {
        Some(
            self.config_folder(home, env)?
                .join("skills")
                .join("pinrail")
                .join("SKILL.md"),
        )
    }

    fn parse_hook(&self, event: &str, input: &Value, _env: Env) -> Option<HookReport> {
        if input.get("parent_session_id").is_some() {
            return None;
        }
        let session = text(input, "session_id")?;
        let mut detail = common(input);
        detail.cwd = text(input, "working_dir").or(detail.cwd);
        let event = match event {
            "session-start" => HookEvent::Started {
                source: start_source(input).unwrap_or(StartSource::Startup),
            },
            "prompt" => {
                detail.prompt = text(input, "message").or_else(|| text(input, "prompt"));
                HookEvent::Prompt
            }
            "tool" => HookEvent::Working,
            "permission" => {
                detail.tool = text(input, "tool_name");
                detail.summary =
                    summary(input.get("tool_input")).or_else(|| text(input, "message"));
                HookEvent::NeedsInput {
                    kind: WaitKind::Permission,
                }
            }
            "notification" => {
                if text(input, "notification_type").as_deref() != Some("elicitation_dialog") {
                    return None;
                }
                detail.summary = text(input, "message");
                HookEvent::NeedsInput {
                    kind: WaitKind::Question,
                }
            }
            "stop" => {
                let end = match text(input, "reason")?.as_str() {
                    "completed" => {
                        detail.reply = text(input, "last_assistant_message");
                        TurnEnd::Done
                    }
                    "failed" => {
                        detail.error = text(input, "error");
                        TurnEnd::Failed
                    }
                    "interrupted" => TurnEnd::Interrupted,
                    _ => return None,
                };
                HookEvent::TurnEnded { end }
            }
            "session-end" => {
                detail.reason = text(input, "reason");
                HookEvent::Ended
            }
            _ => return None,
        };
        Some(HookReport {
            session,
            event,
            detail,
        })
    }

    fn prompt_context(&self, note: &str) -> Option<String> {
        Some(serde_json::json!({ "additional_context": note }).to_string())
    }

    fn integration(&self, home: &Path, env: Env) -> Option<Integration> {
        let entry = |event, hook| HookEntry::new("goose", event, None, hook);
        Some(Integration {
            kind: Kind::Hooks,
            file: plugin_hooks_path(home, env),
            layout: Layout::Settings,
            entries: vec![
                entry("SessionStart", "session-start"),
                entry("UserPromptSubmit", "prompt"),
                entry("PostToolUse", "tool").in_background(),
                entry("PostToolUseFailure", "tool").in_background(),
                entry("PermissionRequest", "permission").in_background(),
                entry("Notification", "notification").in_background(),
                entry("Stop", "stop"),
                entry("SessionEnd", "session-end"),
            ],
        })
    }

    fn start(&self, request: &StartRequest) -> Option<StartPlan> {
        let mut argv = vec![
            "goose".to_string(),
            "session".to_string(),
            "--session-id".to_string(),
            request.session_id.to_string(),
        ];
        argv.extend(request.extra_args.iter().cloned());
        Some(StartPlan {
            argv,
            session: Some(request.session_id.to_string()),
            type_task: request
                .task
                .filter(|task| !task.trim().is_empty())
                .map(str::to_string),
        })
    }

    fn resume(&self, session: &str) -> Option<Vec<String>> {
        resumable_id(session).then(|| {
            ["goose", "session", "--resume", "--session-id", session]
                .map(str::to_string)
                .to_vec()
        })
    }

    fn resume_with(&self, session: &str, extra: &[String]) -> Option<Vec<String>> {
        let mut argv = vec!["goose".to_string(), "session".to_string()];
        argv.extend(extra.iter().cloned());
        argv.extend([
            "--resume".to_string(),
            "--session-id".to_string(),
            session.to_string(),
        ]);
        resumable_id(session).then_some(argv)
    }

    fn submit(&self) -> Option<SubmitPlan> {
        Some(PASTE_AND_ENTER)
    }

    fn prompt_may_start_session(&self) -> bool {
        true
    }

    fn own_flags(&self) -> &'static [&'static str] {
        &[
            "--session-id",
            "--id",
            "--resume",
            "-r",
            "--fork",
            "--name",
            "-n",
            "--path",
        ]
    }

    fn args_example(&self) -> Option<&'static str> {
        Some("--provider openai --model gpt-5.4")
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::connection::SkillFiles;
    use crate::connection::testing::{Case, connects_and_removes, env, home_with, no_shell, skill};

    #[test]
    fn it_does_not_disable_its_checks_through_arguments() {
        crate::agent::testing::recognizes(
            &Goose,
            &[],
            &[&["--provider", "openai"], &["--model", "gpt-5.4"]],
        );
    }

    #[test]
    fn goose_paths_follow_its_environment() {
        let home = home_with(&[".config/goose"]);
        let root = tempfile::tempdir().unwrap();
        let root_value = root.path().display().to_string();
        let with_root = |key: &str| (key == "GOOSE_PATH_ROOT").then(|| root_value.clone());
        fs::create_dir_all(root.path().join("config")).unwrap();

        assert_eq!(
            Goose.config_folder(home.path(), &with_root),
            Some(root.path().join("config"))
        );
        assert_eq!(
            Goose.skill_path(home.path(), &with_root),
            Some(root.path().join("config/skills/pinrail/SKILL.md"))
        );
        assert_eq!(
            Goose.integration(home.path(), &with_root).unwrap().file,
            root.path().join(".agents/plugins/pinrail/hooks/hooks.json")
        );

        let xdg = tempfile::tempdir().unwrap();
        let xdg_value = xdg.path().display().to_string();
        let with_xdg = |key: &str| (key == "XDG_CONFIG_HOME").then(|| xdg_value.clone());
        assert_eq!(
            Goose.config_folder(home.path(), &with_xdg),
            Some(xdg.path().join("goose"))
        );
        assert_eq!(
            Goose.integration(home.path(), &with_xdg).unwrap().file,
            home.path().join(".agents/plugins/pinrail/hooks/hooks.json")
        );
    }

    #[test]
    fn it_is_connected_and_removed_with_its_plugin_hooks() {
        let case = Case {
            config: ".config/goose",
            skills: ".config/goose/skills",
            reporting: Some(".agents/plugins/pinrail/hooks/hooks.json"),
            theirs: Some(r#"{"model":"goose-own"}"#),
        };
        connects_and_removes(&Goose, &case, &no_shell);
    }

    #[test]
    fn it_loads_the_skill_even_when_the_persons_skill_is_there() {
        let home = home_with(&[".config/goose"]);
        let dir = home.path().join(".config/goose/skills/pinrail");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), "---\nname: pinrail\n---\nmine\n").unwrap();
        let files = skill("abc");
        let skill = SkillFiles {
            files: &files,
            sha: "abc",
        };
        Goose.connect(home.path(), &env, &skill, &no_shell).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("SKILL.md")).unwrap(),
            "---\nname: pinrail\n---\nmine\n"
        );
        assert_eq!(
            crate::integration::file_state(&Goose.integration(home.path(), &env).unwrap()),
            crate::integration::HookState::Current
        );
    }
}
