use super::*;

/// Upstream hashes are based on every installed pass, even passes we can't publish. Keep only
/// their unpublished changes, so the next valid delta applies to the UI's previous layout.
#[derive(Default)]
pub(super) struct PageDeltas {
    wire_count: usize,
    skipped: BTreeMap<usize, (LivePage, usize)>,
}

impl PageDeltas {
    pub(super) fn wire_page_count(&self) -> usize {
        self.wire_count
    }

    pub(super) fn apply(
        &mut self,
        page_count: usize,
        changed: Vec<PageUpdate>,
        publish: bool,
    ) -> Result<Vec<LivePage>, String> {
        let mut previous = 0;
        let mut added = 0;
        for page in &changed {
            if page.page <= previous || page.page > page_count || !page.valid_display_list() {
                return Err(format!(
                    "Invalid live rtex display list for page {}.",
                    page.page
                ));
            }
            previous = page.page;
            added += usize::from(page.page > self.wire_count);
        }
        if added != page_count.saturating_sub(self.wire_count) {
            return Err("rtex omitted display lists for new pages.".into());
        }
        self.wire_count = page_count;
        self.skipped.retain(|number, _| *number <= page_count);
        let pages = changed.into_iter().map(|page| LivePage {
            number: page.page,
            exact: page.exact,
            dl: page.dl,
        });
        if publish && self.skipped.is_empty() {
            return Ok(pages.collect());
        }
        let mut bytes = self.skipped.values().map(|(_, size)| size).sum::<usize>();
        for page in pages {
            let size = if publish {
                0
            } else {
                serde_json::to_vec(&page.dl)
                    .map_err(|e| format!("Measuring skipped rtex page: {e}"))?
                    .len()
            };
            if let Some((_, old_size)) = self.skipped.insert(page.number, (page, size)) {
                bytes -= old_size;
            }
            bytes += size;
        }
        if publish {
            return Ok(std::mem::take(&mut self.skipped)
                .into_values()
                .map(|(page, _)| page)
                .collect());
        }
        if bytes > MAX_STDOUT_BYTES {
            return Err("Unpublished rtex page deltas exceed the size limit.".into());
        }
        Ok(Vec::new())
    }
}
