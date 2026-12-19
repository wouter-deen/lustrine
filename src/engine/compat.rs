//! Capture fixes for the pinned rtex 0.0.9, applied to a session-local copy of its support files.

use super::*;

const COLORS: &str = r#"getfield(n, "cmd"), getfield(n, "data")"#;
const CAPTURE_COLOR: &str =
    r#"getfield(n, "command") or getfield(n, "cmd"), getfield(n, "data") or """#;
const TYPE1_MAP: &str = r#"
-- LuaTeX reports a TFM name but no font file for legacy math. Use the same
-- kpathsea map as its PDF driver. Entries with custom encodings/transforms
-- cannot be described by a filename and native Type 1 encoding alone.
local type1_map
local function type1_file(name)
  if not type1_map then
    type1_map = {}
    local map = kpse.find_file("pdftex.map", "map")
    local file = map and io.open(map, "rb")
    if file then
      local text = file:read(16 * 1024 * 1024 + 1)
      file:close()
      if text and #text <= 16 * 1024 * 1024 then
        local seen = {}
        for line in text:gmatch("[^\r\n]+") do
          local tfm = line:match("^%s*([%w_.-]+)%s")
          local pfb = line:match("^%s*[%w_.-]+%s+[%w_.-]+%s+<<?([%w_.-]+%.pfb)%s*$")
          if tfm then
            type1_map[tfm] = not seen[tfm] and pfb or false
            seen[tfm] = true
          end
        end
      end
    end
  end
  local pfb = type1_map[name]
  local path = pfb and kpse.find_file(pfb, "type1 fonts")
  if path and (path:sub(1,1) == "/" or path:match("^%a:[/\\]")) then return path end
end
"#;
const FONT_DESCRIPTOR: &str = "  descriptor_cache[f] = d";
const RESOLVE_FONT: &str = r#"  if d.format == "unknown" and not d.filename and d.name and (d.type == "unknown" or d.type == "real") then
    local path = type1_file(d.name)
    if path then d.filename, d.format = path, "type1" end
  end
"#;
const CAPTURE_IMAGE: &str = "function C.image(index, file, page, pages)\n";
const RESOLVE_IMAGE: &str = r#"  local path = kpse.find_file(file, "tex")
  if path then
    if not (path:sub(1,1) == "/" or path:match("^%a:[/\\]")) then
      path = lfs.currentdir() .. "/" .. path
    end
    if path:match("%.[Ee][Pp][Ss]$") then
      local asset = io.open(path .. ".lustrine.png", "rb")
      if asset then asset:close(); path = path .. ".lustrine.png" end
    end
    file = path
  end
"#;

// rtex 0.0.9 silences hyperref's link whatsits (pdf_start_link, pdf_end_link,
// pdf_dest) because they carry no ink. Lustrine captures them as display-list
// items so preview links can be followed to their actual typeset targets
// instead of inferring targets from glyph colors.
const LINK_VARS_OLD: &str =
    r#"local ws_open, ws_write, ws_close, ws_savepos = W.open, W.write, W.close, W.save_pos"#;
const LINK_VARS_NEW: &str = r#"local ws_open, ws_write, ws_close, ws_savepos = W.open, W.write, W.close, W.save_pos
local ws_start_link, ws_end_link, ws_dest = W.pdf_start_link, W.pdf_end_link, W.pdf_dest"#;

// Horizontal-list traversal: cur_h/base_v are the current pen position in sp.
const LINK_HLIST_OLD: &str = r#"        elseif silent_whatsit(sub) then
          -- bookkeeping whatsits (\write, luaotfload, hyperref) produce no output"#;
const LINK_HLIST_NEW: &str = r#"        elseif sub == ws_start_link then
          st:emit({ "L", "start", cur_h, base_v, getfield(n, "attr") or "" })
        elseif sub == ws_end_link then
          st:emit({ "L", "end", cur_h, base_v, "" })
        elseif sub == ws_dest then
          st:emit({ "D", cur_h, base_v, getfield(n, "attr") or "" })
        elseif silent_whatsit(sub) then
          -- bookkeeping whatsits (\write, luaotfload, hyperref) produce no output"#;

// Vertical-list traversal: left/cur_v are the current pen position in sp.
const LINK_VLIST_OLD: &str = r#"      elseif silent_whatsit(sub) then
      elseif sub == ws_save then"#;
const LINK_VLIST_NEW: &str = r#"      elseif sub == ws_start_link then
        st:emit({ "L", "start", left, cur_v, getfield(n, "attr") or "" })
      elseif sub == ws_end_link then
        st:emit({ "L", "end", left, cur_v, "" })
      elseif sub == ws_dest then
        st:emit({ "D", left, cur_v, getfield(n, "attr") or "" })
      elseif silent_whatsit(sub) then
      elseif sub == ws_save then"#;

pub(super) async fn support_dir(project: &TempProject) -> Result<PathBuf, String> {
    let mut command = project.config.command(&project.root, &project.project);
    let mut child = command
        .arg("doctor")
        .spawn()
        .map_err(|e| format!("Cannot locate rtex support files: {e}"))?;
    let pipe = child.stdout.take().expect("rtex doctor stdout is piped");
    let mut reader = BufReader::new(pipe);
    let mut line = Vec::new();
    let installed = timeout(VERSION_TIMEOUT, async {
        read_frame(&mut reader, &mut line, 8192).await?;
        if line != EXPECTED_VERSION {
            return Err(format!("Expected rtex 0.0.9. {CONFIG_HINT}"));
        }
        read_frame(&mut reader, &mut line, 8192).await?;
        let path = std::str::from_utf8(&line)
            .ok()
            .and_then(|line| line.strip_prefix("support files: "))
            .filter(|path| !path.starts_with("missing ("))
            .map(PathBuf::from)
            .ok_or_else(|| format!("Could not locate the rtex support files. {CONFIG_HINT}"))?;
        Ok::<_, String>(path)
    })
    .await
    .map_err(|_| "Timed out locating rtex support files.".to_owned())??;
    let _ = child.kill().await;
    let installed = project
        .project
        .join(installed)
        .canonicalize()
        .map_err(|e| format!("Cannot resolve rtex support files: {e}"))?;
    let dest = project.root.join("rtex-support");
    fs::create_dir(&dest).map_err(stage_error)?;
    for item in fs::read_dir(&installed).map_err(stage_error)? {
        let item = item.map_err(stage_error)?;
        let name = item.file_name();
        let original = item.path();
        let path = dest.join(&name);
        match name.to_str() {
            Some("rtex-dl-walk.lua" | "rtex-dl-fonts.lua" | "rtex-capture.lua") => {
                let code = fs::read_to_string(original).map_err(stage_error)?;
                let code = adapt(name.to_str().expect("matched filename"), &code);
                fs::write(path, code).map_err(stage_error)?;
            }
            _ => link(&original, &path).map_err(stage_error)?,
        }
    }
    Ok(dest)
}

fn stage_error(error: io::Error) -> String {
    format!("Cannot stage rtex's native capture support: {error}")
}

#[cfg(unix)]
fn link(original: &Path, path: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(original, path)
}

#[cfg(windows)]
fn link(original: &Path, path: &Path) -> io::Result<()> {
    if original.is_dir() {
        std::os::windows::fs::symlink_dir(original, path)
    } else {
        fs::copy(original, path).map(|_| ())
    }
}

fn adapt(name: &str, code: &str) -> String {
    match name {
        "rtex-dl-walk.lua" => {
            let patched = code
                .replace(COLORS, CAPTURE_COLOR)
                .replace(LINK_VARS_OLD, LINK_VARS_NEW)
                .replace(LINK_HLIST_OLD, LINK_HLIST_NEW)
                .replace(LINK_VLIST_OLD, LINK_VLIST_NEW);
            // Refuse to ship a partially patched walker: every anchor must match.
            if patched.contains(LINK_HLIST_OLD)
                || patched.contains(LINK_VLIST_OLD)
                || !patched.contains("ws_start_link")
            {
                eprintln!("rtex-dl-walk.lua link-capture patch did not fully apply");
            }
            patched
        }
        "rtex-dl-fonts.lua" if code.contains(FONT_DESCRIPTOR) => format!(
            "{TYPE1_MAP}{}",
            code.replace(FONT_DESCRIPTOR, &format!("{RESOLVE_FONT}{FONT_DESCRIPTOR}"))
        ),
        "rtex-capture.lua" => {
            code.replace(CAPTURE_IMAGE, &format!("{CAPTURE_IMAGE}{RESOLVE_IMAGE}"))
        }
        _ => code.to_owned(),
    }
}
