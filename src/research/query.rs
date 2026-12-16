//! Two read-only v1 queries. No shell, command strings, plug-ins or archive-supplied arguments.
use super::paths::{artifact, checked, name};
use crate::settings::tr;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::HashSet, io::Read, path::{Path, PathBuf}, process::{Command, Stdio}, thread, time::{Duration, Instant}};

pub(super) type Reply<T> = Result<T, &'static str>;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Connection {
    pub python: PathBuf, pub kit: PathBuf, pub home: PathBuf, pub case: String,
    pub kite: PathBuf, pub repo: PathBuf, pub alias: String, pub git: PathBuf,
}

#[derive(Deserialize)]
pub(super) struct Overview {
    v: u32, pub case: String, pub memory: String, pub rounds: Vec<Round>,
    pub pending: Vec<Pending>, pub artifacts: Vec<Artifact>,
}
#[derive(Deserialize)]
pub(super) struct Round {
    pub id: String, pub question: String, pub scope: String, pub rule: String,
    pub runs: Vec<Run>, pub judgments: Vec<Judgment>,
}
#[derive(Deserialize)]
pub(super) struct Run {
    #[serde(rename = "ref")] pub pin: String, pub code: String, pub current: bool,
}
#[derive(Deserialize)]
pub(super) struct Judgment {
    pub id: String, pub kind: Kind, pub text: String, pub state: State, pub refs: Vec<String>,
    #[serde(default)] pub roles: Vec<String>,
}
#[derive(Deserialize)]
pub(super) enum Kind { #[serde(rename = "决定")] Decision, #[serde(rename = "建议")] Suggestion }
#[derive(Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum State { Active, Review, Replaced }
#[derive(Deserialize)]
pub(super) struct Pending {
    pub id: String, pub reason: String, #[serde(default)] pub kind: String,
}
#[derive(Deserialize)]
pub(super) struct Artifact { pub path: String, pub kind: Asset }
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Asset { Report, Artifact }

#[derive(Deserialize)]
pub(super) struct Receipts {
    v: u32, case: String, pub repo: String, pub jobs: Vec<Job>, pub artifacts: Vec<Remote>,
}
#[derive(Deserialize)]
pub(super) struct Job { pub round: String, pub name: String, pub state: String }
#[derive(Deserialize)]
pub(super) struct Remote {
    pub round: String, pub job: String, pub name: String, pub state: String, pub until: serde_json::Value,
}

fn invalid() -> &'static str { tr("响应无效，已隐藏内容。请核对工具版本、课题和仓库代号。", "Response hidden. Check tool version, case and repository alias.") }
fn bad_path() -> &'static str { tr("路径不可用。请选本机绝对路径，工具与档案分开，不经过链接。", "Use absolute local paths without links. Keep tools separate from Home.") }
fn separate(a: &Path, b: &Path) -> bool { !a.starts_with(b) && !b.starts_with(a) }
fn dir(p: &Path) -> Reply<PathBuf> { checked(p, true).map_err(|_| bad_path()) }

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Reply<T> {
    let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.contains(&b'\n') || line.contains(&b'\r') { return Err(invalid()) }
    serde_json::from_slice(line).map_err(|_| invalid())
}

impl Overview {
    pub fn round(&self, id: &str) -> Option<&Round> { self.rounds.iter().find(|r| r.id == id) }
    pub fn run(&self, pin: &str) -> Option<&Run> {
        let (round, run) = pin.split_once('/')?;
        self.round(round)?.runs.iter().find(|r| r.pin == run)
    }
    pub fn reviews(&self) -> usize { self.rounds.iter().flat_map(|r| &r.judgments).filter(|j| j.state == State::Review).count() }

    fn validate(mut self, case: &str, folder: &Path) -> Reply<Self> {
        if self.v != 1 || self.case != case { return Err(invalid()) }
        let mut ids = HashSet::new();
        for r in &self.rounds {
            let mut runs = HashSet::new();
            let mut judgments = HashSet::new();
            if !name(&r.id) || !ids.insert(&r.id) || r.runs.iter().any(|v| !name(&v.pin) || !runs.insert(&v.pin)) { return Err(invalid()) }
            for j in &r.judgments {
                if !name(&j.id) || !judgments.insert(&j.id) || j.refs.iter().any(|p| !p.split_once('/').is_some_and(|(a,b)| name(a) && name(b))) { return Err(invalid()) }
                let id = format!("{}/{}", r.id, j.id);
                if j.state == State::Review && !self.pending.iter().any(|p| p.id == id) {
                    self.pending.push(Pending { id, kind: "review".into(), reason: tr("原判断标为待复核，需回查依据。", "Home marked this judgment for review. Check its evidence.").into() });
                }
            }
        }
        for a in &self.artifacts {
            artifact(folder, &a.path, matches!(a.kind, Asset::Report)).map_err(|_| tr("产物路径已变动或不安全，请核对后刷新。", "An artifact moved or is unsafe. Verify and refresh."))?;
        }
        self.rounds.sort_by_cached_key(|r| std::cmp::Reverse(r.id.trim_start_matches('R').parse::<u64>().unwrap_or_default()));
        self.pending.sort_by_key(|p| (p.kind == "memory" || p.id.starts_with("memory/"), p.kind != "review"));
        Ok(self)
    }
}

impl Connection {
    pub fn with_kite(&self) -> bool { !self.kite.as_os_str().is_empty() || !self.repo.as_os_str().is_empty() || !self.alias.is_empty() }

    fn python(&self, script: &Path, cwd: &Path) -> Reply<Command> {
        let interpreter = tr("请核对受信 Python 的本机可执行文件路径。", "Check the local trusted Python executable.");
        let python = super::paths::local(&self.python, false).map_err(|_| interpreter)?;
        let basename = python.file_stem().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
        let valid = basename.strip_prefix("python").is_some_and(|n| n.chars().all(|c| c.is_ascii_digit() || c == '.'));
        if !valid || (cfg!(windows) && python.extension().is_none_or(|x| !x.eq_ignore_ascii_case("exe"))) || python.starts_with(&self.home) {
            return Err(interpreter)
        }
        let mut cmd = Command::new(python);
        let entry = checked(script, false).map_err(|_| tr("工具入口不可用，请检查工具根及脚本是否为普通文件。", "Check the tool root and its entry script. Links are not allowed."))?;
        cmd.arg("-B").arg(entry).current_dir(cwd).env_clear()
            .env("PYTHONNOUSERSITE", "1").env("PYTHONUTF8", "1").env("PYTHONIOENCODING", "utf-8");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
            if let Some(root) = std::env::var_os("SystemRoot") { cmd.env("SystemRoot", root); }
        }
        Ok(cmd)
    }

    pub fn overview(&mut self) -> Reply<Overview> {
        if !name(&self.case) { return Err(tr("请填写一个有效课题代号。", "Enter one valid case ID.")) }
        self.home = dir(&self.home).map_err(|_| tr("请检查独立档案根目录的本机绝对路径，不能经过链接。", "Check the absolute local Home path. Links are not allowed."))?;
        let work = self.home.join("work");
        if dir(&work)? != work || matches!(self.case.as_str(), "reading" | "knowledge") { return Err(bad_path()) }
        let folder = work.join(&self.case);
        // Registration can precede a case's first round. Do not create the missing folder.
        match folder.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) if dir(&folder)? == folder => {}
            _ => return Err(bad_path()),
        }
        let kit = dir(&self.kit).map_err(|_| tr("请检查 Home 工具根的本机绝对路径，不能经过链接。", "Check the absolute local Home tool path. Links are not allowed."))?;
        if !separate(&kit, &self.home) { return Err(bad_path()) }
        let mut cmd = self.python(&kit.join("home.py"), &kit)?;
        cmd.arg("--home").arg(&self.home).arg("overview").arg(&self.case).arg("--json");
        run::<Overview>(cmd)?.validate(&self.case, &folder)
    }

    pub fn status(&self) -> Reply<Receipts> {
        let kite = dir(&self.kite)?;
        let repo = dir(&self.repo)?;
        if !name(&self.case) || !name(&self.alias) || !separate(&kite, &self.home) || !separate(&repo, &self.home)
            || !separate(&kite, &repo) || dir(&repo.join(".git")).is_err() || self.python.starts_with(&repo) {
            return Err(tr("核对 Kite 工具根、仓库代号和含 .git 目录的独立工作目录。", "Check the Kite root, alias and separate working directory with a .git directory."))
        }
        let git = super::paths::local(&self.git, false).map_err(|_| bad_path())?;
        let exe = if cfg!(windows) { "git.exe" } else { "git" };
        if git.file_name().is_none_or(|f| !f.eq_ignore_ascii_case(exe)) || git.starts_with(&repo) || git.starts_with(&self.home)
            || repo.join(exe).symlink_metadata().is_ok() || (cfg!(windows) && self.python.with_file_name(exe).symlink_metadata().is_ok()) {
            return Err(tr("请核对受信 Git 路径及工作目录中的同名程序。", "Check the trusted Git path and shadowing executables."))
        }
        let mut cmd = self.python(&kite.join("kite/kite.py"), &repo)?;
        cmd.env("PATH", git.parent().unwrap()).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" });
        cmd.arg("--case").arg(&self.case).arg("status").arg("--json");
        let r = run::<Receipts>(cmd)?;
        if r.v != 1 || r.case != self.case || r.repo != self.alias ||
            r.artifacts.iter().any(|a| !(a.until.is_null() || a.until.is_string() || a.until.is_number())) { return Err(invalid()) }
        Ok(r)
    }
}

fn run<T: DeserializeOwned>(mut cmd: Command) -> Reply<T> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    let failed = tr("无法查询。请检查受信工具、目录和课题注册后重试。", "Query failed. Check trusted tools, folders and case registration.");
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| failed)?;
    let mut pipe = child.stdout.take().unwrap().take(LIMIT + 1);
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).map(|_| bytes)
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) if !s.success() => return Err(failed),
            Ok(Some(_)) if reader.is_finished() => break,
            Ok(_) if start.elapsed() < Duration::from_secs(12) => thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(tr("查询超时或中断，请检查工具后重试。", "Query timed out or stopped. Check the tool and retry."))
            }
        }
    }
    let bytes = reader.join().map_err(|_| failed)?.map_err(|_| failed)?;
    if bytes.len() as u64 > LIMIT { return Err(invalid()) }
    decode(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> serde_json::Value {
        json!({"v":1, "case":"rank", "memory":"采用 B", "artifacts":[],
            "rounds":[
                {"id":"R9","question":"A","scope":"","rule":"","runs":[
                    {"ref":"A.1","code":"rec@v","current":false},{"ref":"A.2","code":"rec@v","current":true}],"judgments":[]},
                {"id":"R18","question":"B?","scope":"dev","rule":"macro","runs":[],
                    "judgments":[{"id":"J2","kind":"决定","text":"采用 B","state":"review","refs":["R18/B.1","R9/A.1"]}]}],
            "pending":[{"id":"R18/J2","reason":"A.1 已更正为 A.2"}]})
    }

    fn parse(x: &serde_json::Value, case: &str) -> Reply<Overview> {
        decode::<Overview>(&serde_json::to_vec(x).unwrap())?.validate(case, Path::new(""))
    }

    #[test]
    fn review_follows_the_pinned_revision_not_memory_or_a_task() {
        let mut v = sample();
        let o = parse(&v, "rank").unwrap();
        assert_eq!((o.reviews(), o.pending.len()), (1, 1));
        assert_eq!(o.rounds[0].id, "R18");
        assert!(!o.run("R9/A.1").unwrap().current && o.run("R9/A.2").unwrap().current);
        assert!(o.run("R18/B.1").is_none());
        v["pending"] = json!([]);
        assert_eq!(parse(&v, "rank").unwrap().pending[0].id, "R18/J2");
        v["rounds"][1]["judgments"][0]["state"] = json!("replaced");
        v["pending"] = json!([{"id":"memory/R18/J3","kind":"memory","reason":"旧记忆"}]);
        let o = parse(&v, "rank").unwrap();
        assert_eq!(o.reviews(), 0);
        assert_eq!(o.pending[0].kind, "memory");
        assert!(o.round("R18").unwrap().judgments[0].state == State::Replaced);
    }

    #[test]
    fn malformed_or_other_case_never_becomes_an_empty_success() {
        let mut v = sample();
        assert!(parse(&v, "sky").is_err());
        assert!(decode::<Overview>(format!("{v}\n{v}\n").as_bytes()).is_err());
        assert!(decode::<Overview>(format!("{v}\r\n").as_bytes()).is_ok());
        for (k, value) in [("v", json!(2)), ("rounds", json!(null)), ("pending", json!({}))] {
            let mut malformed = v.clone();
            malformed[k] = value;
            assert!(parse(&malformed, "rank").is_err());
        }
        v["rounds"][1]["judgments"][0]["refs"] = json!(["sky/R9/A.1"]);
        assert!(parse(&v, "rank").is_err());
        let empty = json!({"v":1, "case":"sky", "memory":"", "rounds":[], "pending":[], "artifacts":[]});
        assert!(parse(&empty, "sky").unwrap().rounds.is_empty());
    }
}
