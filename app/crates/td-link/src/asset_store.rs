//! In-memory Device side of the v2 Asset protocol. The engine owns the store and serializes access.

use std::collections::BTreeMap;
use std::ops::Bound::{Excluded, Unbounded};

use td_core::frame::{Body, CHUNK_DATA_MAX};
use td_host::{
    deck_assets::GIF_MIN_DELAY_MS,
    gif_normalize::{AnimLimits, inspect_normalized},
    icon_pack,
};

use crate::asset::{
    ASSET_BYTES_MAX, ASSET_PAGE, AssetCommitted, AssetDeleted, AssetFormat, AssetItem, AssetPage,
    AssetReason, AssetSpace, PutOpened, asset_id, jpeg_size, valid_asset_id,
};

struct Stored {
    format: AssetFormat,
    data: Vec<u8>,
}

struct Upload {
    xfer: u8,
    id: String,
    format: AssetFormat,
    bytes: usize,
    data: Vec<u8>,
}

type CommitResult = Result<AssetCommitted, AssetReason>;

/// Owns committed Assets and at most one open Asset transfer. Protocol methods use bare SHA-256
/// ids. The renderer looks up Assets by the `sha256:<id>` reference stored in a Layout.
pub struct AssetStore {
    total_bytes: u64,
    max_asset_bytes: usize,
    gif: Option<AnimLimits>,
    jpeg: Option<(u16, u16)>,
    assets: BTreeMap<String, Stored>,
    upload: Option<Upload>,
    last_end: Option<(u8, CommitResult)>,
    last_xfer: u8,
}

impl AssetStore {
    /// Creates an empty store. `gif` and `jpeg` enable those formats and set their media limits.
    /// `max_asset_bytes` is clamped to the protocol ceiling.
    pub fn new(
        total_bytes: u64,
        max_asset_bytes: usize,
        gif: Option<AnimLimits>,
        jpeg: Option<(u16, u16)>,
    ) -> Self {
        Self {
            total_bytes,
            max_asset_bytes: max_asset_bytes.min(ASSET_BYTES_MAX),
            gif,
            jpeg,
            assets: BTreeMap::new(),
            upload: None,
            last_end: None,
            last_xfer: 0,
        }
    }

    pub fn get(&self, reference: &str) -> Option<&[u8]> {
        self.assets
            .get(reference.strip_prefix("sha256:")?)
            .map(|asset| asset.data.as_slice())
    }

    pub fn stat(&self) -> AssetSpace {
        let used_bytes = self
            .assets
            .values()
            .map(|asset| asset.data.len() as u64)
            .sum::<u64>();
        let reserved_bytes = self.upload.as_ref().map_or(0, |upload| upload.bytes as u64);
        AssetSpace {
            total_bytes: self.total_bytes,
            used_bytes,
            reserved_bytes,
            free_bytes: self
                .total_bytes
                .saturating_sub(used_bytes)
                .saturating_sub(reserved_bytes),
        }
    }

    pub fn list(&self, after: Option<&str>) -> Result<AssetPage, AssetReason> {
        let lower = match after {
            Some(id) if valid_asset_id(id) => Excluded(id),
            Some(_) => return Err(AssetReason::Args),
            None => Unbounded,
        };
        let mut remaining = self.assets.range::<str, _>((lower, Unbounded));
        let items: Vec<_> = remaining
            .by_ref()
            .take(ASSET_PAGE)
            .map(|(id, asset)| AssetItem {
                id: id.clone(),
                bytes: asset.data.len() as u64,
                format: asset.format,
            })
            .collect();
        let next = remaining
            .next()
            .and_then(|_| items.last())
            .map(|item| item.id.clone());
        Ok(AssetPage { items, next })
    }

    pub fn put(
        &mut self,
        id: &str,
        bytes: u64,
        format: AssetFormat,
    ) -> Result<PutOpened, AssetReason> {
        if !valid_asset_id(id) || bytes == 0 {
            return Err(AssetReason::Args);
        }
        let format_limit = match format {
            // Matches td_link_files.c td_link_asset_put, which refuses an oversized TDI1 with size at put.
            AssetFormat::Tdi1 => icon_pack::FILE_BYTES,
            AssetFormat::Gif => self.gif.as_ref().ok_or(AssetReason::Format)?.max_bytes,
            AssetFormat::Jpeg => {
                self.jpeg.ok_or(AssetReason::Format)?;
                self.max_asset_bytes
            }
        };
        if bytes > self.max_asset_bytes.min(format_limit) as u64 {
            return Err(AssetReason::Size);
        }
        if let Some(asset) = self.assets.get(id) {
            if asset.data.len() as u64 != bytes || asset.format != format {
                return Err(AssetReason::Format);
            }
            return Ok(PutOpened {
                present: true,
                xfer: None,
            });
        }
        if self.upload.is_some() {
            return Err(AssetReason::Busy);
        }
        if bytes > self.stat().free_bytes {
            return Err(AssetReason::Full);
        }
        let bytes = bytes as usize;
        let mut data = Vec::new();
        data.try_reserve_exact(bytes)
            .map_err(|_| AssetReason::Memory)?;
        let xfer = self.last_xfer.wrapping_add(1).max(1);
        self.last_xfer = xfer;
        self.last_end = None;
        self.upload = Some(Upload {
            xfer,
            id: id.to_owned(),
            format,
            bytes,
            data,
        });
        Ok(PutOpened {
            present: false,
            xfer: Some(xfer),
        })
    }

    /// Accepts only the next chunk at its implied offset. Duplicate, missing and malformed chunks
    /// receive the same cumulative ack, and a chunk for another transfer receives no reply.
    pub fn chunk(&mut self, xfer: u8, idx: u16, data: &[u8]) -> Option<Body> {
        let upload = self.upload.as_mut().filter(|upload| upload.xfer == xfer)?;
        let offset = usize::from(idx) * CHUNK_DATA_MAX;
        let expected = (upload.bytes - upload.data.len()).min(CHUNK_DATA_MAX);
        if offset == upload.data.len() && expected > 0 && data.len() == expected {
            upload.data.extend_from_slice(data);
        }
        let next = upload.data.len().div_ceil(CHUNK_DATA_MAX) as u16;
        Some(Body::Ack { xfer, next })
    }

    pub fn end(&mut self, xfer: u8) -> Result<AssetCommitted, AssetReason> {
        if xfer == 0 {
            return Err(AssetReason::Args);
        }
        let Some(upload) = self.upload.as_ref().filter(|upload| upload.xfer == xfer) else {
            return self
                .last_end
                .as_ref()
                .filter(|(done, _)| *done == xfer)
                .map_or(Err(AssetReason::State), |(_, reply)| reply.clone());
        };
        if upload.data.len() != upload.bytes {
            return Err(AssetReason::Incomplete);
        }
        let upload = self.upload.take().expect("matched an open Asset transfer");
        let result = self.commit(upload);
        self.last_end = Some((xfer, result.clone()));
        result
    }

    fn commit(&mut self, upload: Upload) -> CommitResult {
        if asset_id(&upload.data) != upload.id {
            return Err(AssetReason::Hash);
        }
        self.validate(upload.format, &upload.data)?;
        let reply = AssetCommitted {
            id: upload.id.clone(),
            bytes: upload.bytes as u64,
        };
        self.assets.insert(
            upload.id,
            Stored {
                format: upload.format,
                data: upload.data,
            },
        );
        Ok(reply)
    }

    fn validate(&self, format: AssetFormat, data: &[u8]) -> Result<(), AssetReason> {
        match format {
            AssetFormat::Tdi1 if icon_pack::is_icon(data) => Ok(()),
            AssetFormat::Gif => {
                let limits = self.gif.as_ref().ok_or(AssetReason::Format)?;
                let info = inspect_normalized(data).map_err(|_| AssetReason::Format)?;
                if info.width > limits.image.0
                    || info.height > limits.image.1
                    || info.frames > limits.max_frames
                    || info.min_delay_ms < limits.min_delay_ms.max(GIF_MIN_DELAY_MS)
                    || usize::from(info.width) * usize::from(info.height) * info.frames
                        > limits.max_frame_pixels_total
                {
                    return Err(AssetReason::Format);
                }
                Ok(())
            }
            AssetFormat::Jpeg => {
                let max = self.jpeg.ok_or(AssetReason::Format)?;
                let size = jpeg_size(data).ok_or(AssetReason::Format)?;
                if size.0 > max.0 || size.1 > max.1 {
                    return Err(AssetReason::Size);
                }
                Ok(())
            }
            AssetFormat::Tdi1 => Err(AssetReason::Format),
        }
    }

    /// The engine supplies whether the current Layout or a live image references this id.
    pub fn delete(&mut self, id: &str, in_use: bool) -> Result<AssetDeleted, AssetReason> {
        if !valid_asset_id(id) {
            return Err(AssetReason::Args);
        }
        if self.upload.as_ref().is_some_and(|upload| upload.id == id) {
            return Err(AssetReason::Busy);
        }
        if in_use {
            return Err(AssetReason::InUse);
        }
        Ok(AssetDeleted {
            deleted: self.assets.remove(id).is_some(),
        })
    }

    /// Releases the reservation when the engine disconnects or cancels an incomplete upload.
    pub fn abort_upload(&mut self) {
        self.upload = None;
    }
}
