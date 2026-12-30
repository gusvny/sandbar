use super::*;

#[derive(Debug, Clone)]
pub struct KnowledgeState {
    pub entries: BTreeMap<String, Vec<KnowledgeEntry>>,
    pub errors: BTreeMap<String, String>,
    pub filter: crate::knowledge::Filter,
    pub draft: String,
    pub text: String,
    pub history_folded: BTreeMap<String, bool>,
    pub folders: BTreeMap<String, BTreeMap<String, crate::knowledge::Folders>>,
    pub roots: BTreeMap<String, Option<Vec<KnowledgeRoot>>>,
    pub selected: Option<String>,
    pub tabs: BTreeMap<String, FileTab>,
    pub bodies: BTreeMap<String, BTreeMap<String, String>>,
    pub bodies_asked: BTreeSet<(String, String)>,
}

impl Default for KnowledgeState {
    fn default() -> Self {
        KnowledgeState { entries: BTreeMap::new(), errors: BTreeMap::new(), filter: Default::default(), draft: String::new(), text: String::new(), history_folded: BTreeMap::new(), folders: BTreeMap::new(), roots: BTreeMap::new(), selected: None, tabs: BTreeMap::new(), bodies: BTreeMap::new(), bodies_asked: BTreeSet::new() }
    }
}

impl KnowledgeState {
    pub fn history_folded(&self, project: &str) -> bool {
        self.history_folded.get(project).copied().unwrap_or(true)
    }

    pub fn roots(&self, project: &str) -> Option<&[KnowledgeRoot]> {
        self.roots.get(project).and_then(Option::as_deref)
    }

    pub fn folders_mut(&mut self, project: &str, repo: &str) -> &mut crate::knowledge::Folders {
        self.folders.entry(project.to_owned()).or_default().entry(repo.to_owned()).or_insert_with(|| {
            let mut f = crate::knowledge::Folders::default();
            f.open.insert(String::new());
            f
        })
    }
}
