//! Convert bundled EPS for trusted LuaLaTeX runs without enabling TeX shell escape.

use std::{fs, path::Path, process::Stdio, time::Duration};

use tokio::{process::Command, time::timeout};

use super::Bundle;

const MAX_PDF_BYTES: u64 = 8 * 1024 * 1024;
const CONVERSION_LIMIT: Duration = Duration::from_secs(15);
const RULES: &str = concat!(
    // We have already supplied the converted files. Don't ask TeX to launch a converter.
    r"\providecommand\DoNotLoadEpstopdf{}",
    r"\AddToHook{begindocument/end}{\ifdefined\DeclareGraphicsRule",
    r"\DeclareGraphicsRule{.eps}{pdf}{.eps.pdf}{#1.pdf}",
    r"\DeclareGraphicsRule{.EPS}{pdf}{.EPS.pdf}{#1.pdf}\fi}",
);

impl Bundle {
    pub(crate) fn graphics_preamble(&self) -> &'static str {
        if self.files.keys().any(|name| is_eps(name)) {
            RULES
        } else {
            ""
        }
    }

    /// Keep the page native: only the individual EPS graphic needs a bitmap for GPUI.
    pub(crate) async fn prepare_preview_graphics(&self, project: &Path) -> Result<(), String> {
        self.prepare_graphics(project).await?;
        let eps: Vec<_> = self
            .files
            .keys()
            .filter(|name| is_eps(name))
            .cloned()
            .collect();
        if eps.is_empty() {
            return Ok(());
        }
        let gs = crate::pdf::find_ghostscript()?;
        let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
        timeout(CONVERSION_LIMIT, async {
            for name in eps {
                let source = project.join(format!("{name}.pdf"));
                let dest = project.join(format!("{name}.lustrine.png"));
                render_asset(&gs, temp.path(), &source, &dest)
                    .await
                    .map_err(|error| {
                        format!("Cannot prepare bundled EPS {name} for native preview: {error}")
                    })?;
            }
            Ok(())
        })
        .await
        .map_err(|_| "Bundled EPS preview preparation exceeded 15 seconds.".to_owned())?
    }

    /// Run only inside the existing trusted preview/export path, after staging the bundle.
    pub(crate) async fn prepare_graphics(&self, project: &Path) -> Result<(), String> {
        let pending: Vec<_> = self
            .files
            .iter()
            .filter(|(name, _)| is_eps(name) && !self.files.contains_key(&format!("{name}.pdf")))
            .collect();
        if pending.is_empty() {
            return Ok(());
        }
        if !cfg!(unix) {
            return Err(
                "Bundled EPS conversion currently requires a Unix host with Ghostscript.".into(),
            );
        }
        let gs = crate::pdf::find_ghostscript()
            .map_err(|error| format!("This project has EPS graphics. {error}"))?;
        let temp = tempfile::tempdir()
            .map_err(|error| format!("Cannot prepare EPS conversion: {error}"))?;
        let work = temp
            .path()
            .canonicalize()
            .map_err(|error| format!("Cannot resolve EPS conversion workspace: {error}"))?;
        timeout(CONVERSION_LIMIT, async {
            for (name, eps) in pending {
                convert(&gs, &work, &eps.0, &project.join(format!("{name}.pdf")))
                    .await
                    .map_err(|error| format!("Cannot convert bundled EPS {name}: {error}"))?;
            }
            Ok(())
        })
        .await
        .map_err(|_| "Bundled EPS conversion exceeded 15 seconds.".to_owned())?
    }
}

async fn render_asset(gs: &Path, work: &Path, source: &Path, dest: &Path) -> Result<(), String> {
    let input = work.join("input.pdf");
    let output = work.join("output.png");
    fs::copy(source, &input).map_err(|e| e.to_string())?;
    let status = Command::new("/bin/sh")
        .args([
            "-c",
            "ulimit -f 16384 || exit 125; exec \"$@\"",
            "lustrine-eps-image",
        ])
        .arg(gs)
        .args([
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-sDEVICE=pngalpha",
            "-dFirstPage=1",
            "-dLastPage=1",
            "-dMaxBitmap=67108864",
            "-r288",
            "-sOutputFile=output.png",
            "-f",
            "input.pdf",
        ])
        .env_clear()
        .env("TMPDIR", work)
        .current_dir(work)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status()
        .await
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("Ghostscript exited with {status}."));
    }
    let bytes = fs::read(&output).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_PDF_BYTES || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("Ghostscript did not produce a PNG under 8 MiB.".into());
    }
    use std::io::Write as _;
    fs::File::create_new(dest)
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(|e| e.to_string())?;
    fs::remove_file(output).map_err(|e| e.to_string())
}

fn is_eps(name: &str) -> bool {
    name.ends_with(".eps") || name.ends_with(".EPS")
}

async fn convert(gs: &Path, work: &Path, eps: &[u8], dest: &Path) -> Result<(), String> {
    let input = work.join("input.eps");
    let output = work.join("output.pdf");
    fs::write(&input, eps).map_err(|error| error.to_string())?;
    // Use fixed arguments/filenames, so the bundled names cannot become GS options
    // or output patterns. The file limit also bounds conversion before reading output.
    let status = Command::new("/bin/sh")
        .args([
            "-c",
            "ulimit -f 16384 || exit 125; exec \"$@\"",
            "lustrine-eps",
        ])
        .arg(gs)
        .args([
            "-dSAFER",
            "-dBATCH",
            "-dNOPAUSE",
            "-dEPSCrop",
            "-sDEVICE=pdfwrite",
            "-dCompatibilityLevel=1.5",
            "-sOutputFile=output.pdf",
            "-f",
            "input.eps",
        ])
        .env_clear()
        .env("TMPDIR", work)
        .current_dir(work)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status()
        .await
        .map_err(|error| error.to_string())?;
    if !status.success() {
        return Err(format!("Ghostscript exited with {status}."));
    }
    let metadata = fs::symlink_metadata(&output).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_PDF_BYTES {
        return Err("Ghostscript did not produce a regular PDF under 8 MiB.".into());
    }
    let pdf = fs::read(&output).map_err(|error| error.to_string())?;
    if !pdf.starts_with(b"%PDF-") {
        return Err("Ghostscript did not produce a PDF.".into());
    }
    use std::io::Write as _;
    fs::File::create_new(dest)
        .and_then(|mut file| file.write_all(&pdf))
        .map_err(|error| error.to_string())?;
    fs::remove_file(output).map_err(|error| error.to_string())
}
