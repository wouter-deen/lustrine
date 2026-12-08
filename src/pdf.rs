//! Optional Ghostscript fallback for rasterizing an rtex-provided PDF page.
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use gpui_kit::RenderImage;
use image::{Frame, ImageReader, Limits};
use tokio::{process::Command, time::timeout};

const MAX_PDF_BYTES: usize = 64 * 1024 * 1024;
const MAX_EDGE: f32 = 4096.0;
const TIME_LIMIT: Duration = Duration::from_secs(30);

/// Rasterizes one one-based PDF page. Call on the Tokio background runtime, never the GPUI thread.
pub(crate) async fn rasterize(
    pdf: &[u8],
    page: usize,
    logical_size: (f32, f32),
) -> Result<Arc<RenderImage>, String> {
    if pdf.is_empty() || pdf.len() > MAX_PDF_BYTES {
        return Err("The PDF is empty or exceeds the 64 MiB rasterization limit.".into());
    }
    if page == 0 {
        return Err("PDF page numbers are one-based; page 0 is invalid.".into());
    }
    let (width, height) = logical_size;
    if !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
        || width > MAX_EDGE
        || height > MAX_EDGE
    {
        return Err("Requested PDF preview dimensions must be finite and between 0 and 4096 logical pixels.".into());
    }
    let gs = find_ghostscript()?;
    let temp = tempfile::tempdir()
        .map_err(|e| format!("Could not create private PDF rasterization directory: {e}"))?;
    let input = temp.path().join("input.pdf");
    let output = temp.path().join("page.png");
    fs::write(&input, pdf).map_err(|e| format!("Could not write temporary PDF input: {e}"))?;

    let (width, height) = (width.ceil() as u32, height.ceil() as u32);
    let mut command = Command::new(&gs);
    command
        .env_clear()
        .env("PATH", safe_path())
        .arg("-dSAFER")
        .arg("-dBATCH")
        .arg("-dNOPAUSE")
        .arg("-dQUIET")
        .arg("-sDEVICE=pngalpha")
        .arg("-r96")
        .arg(format!("-g{width}x{height}"))
        .arg("-dFIXEDMEDIA")
        .arg("-dPDFFitPage")
        .arg(format!("-dFirstPage={page}"))
        .arg(format!("-dLastPage={page}"))
        .arg("-dMaxBitmap=67108864")
        .arg(format!("-sOutputFile={}", output.display()))
        .arg(&input)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    let result = timeout(TIME_LIMIT, command.output()).await;
    let result =
        match result {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => {
                return Err(format!(
                    "Could not run Ghostscript at {}: {error}",
                    gs.display()
                ));
            }
            Err(_) => return Err(
                "Ghostscript exceeded the 30-second PDF rasterization limit and was terminated."
                    .into(),
            ),
        };
    if !result.status.success() {
        return Err(format!(
            "Ghostscript failed with status {} while rendering PDF page {page}.",
            result.status
        ));
    }

    let mut reader = ImageReader::open(&output)
        .map_err(|e| format!("Ghostscript did not produce the requested PDF page image: {e}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let mut pixels = reader
        .decode()
        .map_err(|e| format!("Could not decode Ghostscript page image: {e}"))?
        .into_rgba8();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new([Frame::new(pixels)])))
}

pub(crate) fn find_ghostscript() -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Some(override_path) = env::var_os("LUSTRINE_GS") {
        let path = PathBuf::from(override_path);
        if !path.is_absolute() {
            return Err("LUSTRINE_GS must be an absolute path to a locally installed Ghostscript executable.".into());
        }
        return executable_file(&path)
            .then_some(path)
            .ok_or("LUSTRINE_GS does not point to an executable.".into());
    }
    if let Some(path) = env::var_os("PATH") {
        for directory in env::split_paths(&path) {
            if directory.is_absolute() {
                candidates.push(directory.join("gs"));
            }
        }
    }
    #[cfg(target_os = "macos")]
    candidates.extend([
        PathBuf::from("/usr/local/bin/gs"),
        PathBuf::from("/opt/homebrew/bin/gs"),
        PathBuf::from("/usr/bin/gs"),
        PathBuf::from("/opt/local/bin/gs"),
    ]);
    candidates
        .into_iter()
        .find(|path| executable_file(path))
        .ok_or_else(|| {
            "PDF fallback unavailable: install Ghostscript or set LUSTRINE_GS to its absolute path."
                .into()
        })
}

fn executable_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        metadata.is_file()
    })
}

fn safe_path() -> String {
    let mut paths = Vec::new();
    if cfg!(target_os = "macos") {
        paths.extend([
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/Library/TeX/texbin"),
        ]);
    }
    env::join_paths(paths)
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rejects_invalid_request_before_engine_lookup() {
        assert!(
            rasterize(b"%PDF", 0, (100.0, 100.0))
                .await
                .unwrap_err()
                .contains("one-based")
        );
        assert!(rasterize(b"%PDF", 1, (f32::NAN, 100.0)).await.is_err());
        assert!(rasterize(&[], 1, (100.0, 100.0)).await.is_err());
    }

    #[tokio::test]
    #[ignore = "requires a locally installed Ghostscript"]
    async fn rasterizes_fixture_pdf_page_one() {
        let commands = "1 0 0 rg 10 10 50 50 re f\n";
        let mut pdf = String::from("%PDF-1.4\n");
        let stream = format!(
            "<< /Length {} >>\nstream\n{commands}endstream",
            commands.len()
        );
        let mut xref = String::new();
        for (i, object) in [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 72 72] /Contents 4 0 R >>",
            &stream,
        ]
        .iter()
        .enumerate()
        {
            xref.push_str(&format!("{:010} 00000 n \n", pdf.len()));
            pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n", i + 1));
        }
        pdf.push_str(&format!("xref\n0 5\n0000000000 65535 f \n{xref}trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{}\n%%EOF\n", pdf.len()));
        let image = rasterize(pdf.as_bytes(), 1, (96., 96.)).await.unwrap();
        assert!(
            image
                .as_bytes(0)
                .unwrap()
                .as_chunks::<4>()
                .0
                .contains(&[0, 0, 255, 255])
        );
    }
}
