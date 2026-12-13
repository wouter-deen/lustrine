use std::borrow::Cow;

use gpui_kit::{
    AssetSource, Result, SharedString,
    assets::{Assets, icon_assets},
};

// Kit's default source covers its own controls, but not every named Lucide glyph.
icon_assets!(
    WorkspaceIcons,
    [
        ArchiveRestore,
        ArrowUpFromLine,
        Clipboard,
        Clock3,
        Code,
        Download,
        FileInput,
        FileOutput,
        ListTree,
        Package,
        Pencil,
        Quote,
        Save,
        ScanLine,
        Scissors,
        ZoomIn,
    ]
);

pub(crate) struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(icon) = WorkspaceIcons.load(path)? {
            return Ok(Some(icon));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(WorkspaceIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::SvgRenderer;

    use super::*;

    #[test]
    fn supplemental_workspace_icons_render_from_the_application_source() {
        let renderer = SvgRenderer::new(Arc::new(AppAssets));
        for path in WorkspaceIcons.list("icons/").unwrap() {
            let data = AppAssets.load(&path).unwrap().unwrap();
            let image = renderer.render_single_frame(&data, 1.).unwrap();
            let (pixels, _) = image.as_bytes(0).unwrap().as_chunks::<4>();
            assert!(
                pixels.iter().any(|pixel| pixel[3] != 0),
                "{path} rendered blank"
            );
        }
    }
}
