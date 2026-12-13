use super::*;

pub(crate) fn read_asset(path: &Path) -> Result<(String, Vec<u8>), String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Choose a file with a UTF-8 name.")?;
    if is_bibtex_path(name) {
        return Err("Manage BibTeX files in References.".into());
    }
    if !fs::metadata(path)
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("Choose a regular file.".into());
    }
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(MAX_PROJECT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > MAX_PROJECT_BYTES {
        return Err("The file exceeds the 24 MiB project companion limit.".into());
    }
    Ok((name.into(), bytes))
}

impl Bundle {
    pub(crate) fn same_assets(a: Option<&Self>, b: Option<&Self>) -> bool {
        a.into_iter()
            .flat_map(Self::assets)
            .eq(b.into_iter().flat_map(Self::assets))
    }

    pub(crate) fn assets(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.files
            .iter()
            .filter(|(path, _)| !is_bibtex_path(path))
            .map(|(path, file)| (path.as_str(), file.0.as_ref()))
    }

    pub(crate) fn asset(&self, path: &str) -> Option<Arc<[u8]>> {
        self.files
            .get(path)
            .filter(|_| !is_bibtex_path(path))
            .map(|file| file.0.clone())
    }

    pub(crate) fn update_asset(
        current: Option<&Self>,
        old: Option<&str>,
        dest: String,
        replacement: Option<Vec<u8>>,
    ) -> Result<Arc<Self>, String> {
        check_path(&dest)?;
        if is_bibtex_path(&dest) || old.is_some_and(is_bibtex_path) {
            return Err("Manage BibTeX files in References.".into());
        }
        let mut files = current.map_or_else(BTreeMap::new, |bundle| bundle.files.clone());
        let previous = old
            .map(|path| files.remove(path).ok_or("The asset is no longer bundled."))
            .transpose()?;
        let contents = replacement
            .map(|bytes| Contents(bytes.into()))
            .or(previous)
            .ok_or("No asset contents supplied.")?;
        if files.insert(dest, contents).is_some() {
            return Err("An existing project file already has that path.".into());
        }
        Self::new(
            current.map_or_else(|| GENERATED_MAIN.into(), |bundle| bundle.main.clone()),
            files,
            current.and_then(|bundle| bundle.outline.clone()),
            current.is_none_or(|bundle| bundle.generated_entry),
            current.map_or_else(BibliographyStyle::default, Self::bibliography_style),
        )
        .map(Arc::new)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage;

    #[test]
    fn assets_coexist_with_bibliographies_and_survive_move_and_staging() {
        let mut doc = Document::new();
        let bundle =
            Bundle::update_asset(None, None, "images/a.png".into(), Some(vec![1, 2])).unwrap();
        let bundle = Bundle::with_bibtex(
            Some(&bundle),
            MANAGED_BIBTEX.into(),
            "@book{x,title={X}}".into(),
        )
        .unwrap();
        let moved = Bundle::update_asset(
            Some(&bundle),
            Some("images/a.png"),
            "figures/a.png".into(),
            None,
        )
        .unwrap();
        let replaced = Bundle::update_asset(
            Some(&moved),
            Some("figures/a.png"),
            "figures/a.png".into(),
            Some(vec![3]),
        )
        .unwrap();
        assert_eq!(bundle.asset("images/a.png").as_deref(), Some(&[1, 2][..]));
        for path in [
            "references.bib",
            "../a",
            "MAIN.tex",
            "Figures/b.png",
            "figures/a.png",
        ] {
            assert!(
                Bundle::update_asset(Some(&replaced), None, path.into(), Some(vec![0])).is_err(),
                "{path}"
            );
        }
        doc.latex_project = Some(replaced);
        assert!(doc.imported_latex().is_none());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("project.lus");
        storage::save_project(&path, &doc, false).unwrap();
        let reopened = storage::load_project(&path).unwrap();
        let bundle = reopened.latex_project.as_ref().unwrap();
        assert_eq!(bundle.assets().count(), 1);
        assert_eq!(bundle.bibtex_files().count(), 1);
        bundle
            .stage(dir.path(), &reopened.generate().source)
            .unwrap();
        assert_eq!(fs::read(dir.path().join("figures/a.png")).unwrap(), [3]);
    }
}
