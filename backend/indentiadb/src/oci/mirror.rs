//! Same-organization mirrors reuse verified objects. A mirror is an explicit
//! publication rule, managed by organization owners. No arbitrary remote URLs.
use super::*;
#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct Rule {
    source: String,
    pattern: String,
    updated: i64,
    changed: usize,
    skipped: usize,
}
fn matcher(pattern: &str) -> Result<regex::Regex> {
    require(
        !pattern.is_empty()
            && pattern.len() <= 128
            && pattern
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-*?".contains(&c)),
        BAD,
    )?;
    let rule = regex::escape(pattern)
        .replace("\\*", ".*")
        .replace("\\?", ".");
    regex::Regex::new(&format!("^{rule}$")).map_err(|_| BAD)
}
impl Org {
    pub(super) fn configure_mirror(&mut self, c: &Command, u: &Identity) -> Result<String> {
        require(self.owner(u), DENY)?;
        if c.from.is_empty() {
            self.repos.get_mut(&c.repo).ok_or(MISSING)?.mirror = None;
            return Ok("disabled".into());
        }
        let src = self.access(u, &c.from, false)?;
        require(
            src.mirror.is_none()
                && c.repo != c.from
                && !self
                    .repos
                    .values()
                    .any(|r| r.mirror.as_ref().is_some_and(|m| m.source == c.repo)),
            STALE,
        )?;
        matcher(&c.tag)?;
        let dest = self.repos.get_mut(&c.repo).ok_or(MISSING)?;
        require(!dest.archived && !dest.read_only, STALE)?;
        dest.mirror = Some(Rule {
            source: c.from.clone(),
            pattern: c.tag.clone(),
            ..Default::default()
        });
        self.sync(&c.repo, u)?;
        Ok(format!("{} · {}", c.from, c.tag))
    }
    fn sync(&mut self, to: &str, u: &Identity) -> Result<usize> {
        let mut dest = self.repos.remove(to).ok_or(MISSING)?;
        let rule = dest.mirror.as_ref().ok_or(MISSING)?;
        let source = self.repos.get(&rule.source).ok_or(MISSING)?;
        let regex = matcher(&rule.pattern)?;
        let mut changed = 0;
        let mut skipped = 0;
        for (name, t) in &source.tags {
            if !regex.is_match(name) || !t.live() {
                continue;
            }
            if let Some(old) = dest.tags.get(name) {
                if old.digest == t.digest && old.expires == t.expires {
                    continue;
                }
                if old.locked {
                    skipped += 1;
                    continue;
                }
            }
            let (images, blobs) = image::closure(source, &t.digest)?;
            dest.images.extend(images);
            dest.blobs.extend(blobs);
            dest.change(u, name, Some(&t.digest), "mirror")?;
            dest.tags.get_mut(name).ok_or(MISSING)?.expires = t.expires;
            changed += 1;
        }
        dest.prune(u)?;
        let rule = dest.mirror.as_mut().ok_or(MISSING)?;
        rule.updated = now();
        rule.changed = changed;
        rule.skipped = skipped;
        self.repos.insert(to.into(), dest);
        Ok(changed)
    }
}
impl Namespace {
    pub(super) fn propagate(&mut self, source: &str, u: &Identity) -> Result<()> {
        let targets: Vec<_> = self
            .org
            .repos
            .iter()
            .filter(|(_, r)| {
                !r.archived && !r.read_only && r.mirror.as_ref().is_some_and(|m| m.source == source)
            })
            .map(|(k, _)| k.clone())
            .collect();
        for name in targets {
            let count = self.org.sync(&name, u)?;
            if count != 0 {
                self.synced.push((name, count));
            }
        }
        Ok(())
    }
}
