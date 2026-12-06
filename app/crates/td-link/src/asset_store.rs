//! Device side of the v2 Asset protocol. The engine owns the store and serializes access.

use std::collections::{BTreeMap, btree_map::Entry};
use std::fs::{self, File};
use std::io::{self, Read};
use std::ops::Bound::{Excluded, Unbounded};
use std::path::PathBuf;
use std::sync::Arc;

use td_core::frame::{Body, CHUNK_DATA_MAX};
use td_host::{
    deck_assets::GIF_MIN_DELAY_MS,
    gif_normalize::{AnimLimits, GifError, inspect_normalized},
    icon_pack,
};

use crate::asset::{
    ASSET_BYTES_MAX, ASSET_PAGE, AssetCommitted, AssetDeleted, AssetFormat, AssetItem, AssetPage,
    AssetReason, AssetSpace, PutOpened, asset_id, jpeg_size, valid_asset_id,
};

struct Stored {
    format: AssetFormat,
    data: Arc<[u8]>,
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
    used_bytes: u64,
    max_asset_bytes: usize,
    gif: Option<AnimLimits>,
    jpeg: Option<(u16, u16)>,
    directory: Option<PathBuf>,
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
            used_bytes: 0,
            max_asset_bytes: max_asset_bytes.min(ASSET_BYTES_MAX),
            gif,
            jpeg,
            directory: None,
            assets: BTreeMap::new(),
            upload: None,
            last_end: None,
            last_xfer: 0,
        }
    }

    /// Loads the committed files from a Device's Asset directory and saves future commits there.
    /// Files with incomplete, damaged or mismatched contents are left alone and stay unavailable.
    pub fn with_directory(mut self, directory: PathBuf) -> io::Result<Self> {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => Some(entries),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        for entry in entries.into_iter().flatten() {
            let Ok(entry) = entry else {
                continue;
            };
            let name = entry.file_name();
            let Some(id) = name.to_str().filter(|id| valid_asset_id(id)) else {
                continue;
            };
            if self.assets.contains_key(id) || !entry.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let Ok(file) = File::open(entry.path()) else {
                continue;
            };
            let mut data = Vec::new();
            if file
                .take(self.max_asset_bytes as u64 + 1)
                .read_to_end(&mut data)
                .is_err()
            {
                continue;
            }
            let Some(format) = AssetFormat::sniff(&data) else {
                continue;
            };
            if self
                .format_limit(format)
                .is_ok_and(|limit| data.len() <= limit)
                && data.len() as u64 <= self.stat().free_bytes
                && asset_id(&data) == id
                && self.validate(format, &data).is_ok()
            {
                self.used_bytes += data.len() as u64;
                self.assets.insert(
                    id.into(),
                    Stored {
                        format,
                        data: data.into(),
                    },
                );
            }
        }
        self.directory = Some(directory);
        Ok(self)
    }

    /// Narrows JPEG admission for future uploads when the Device reports a smaller display.
    /// Previously committed Assets stay available.
    pub fn limit_jpeg_size(&mut self, width: u16, height: u16) {
        self.jpeg = self.jpeg.map(|(w, h)| (w.min(width), h.min(height)));
    }

    pub fn get(&self, reference: &str) -> Option<&[u8]> {
        self.lookup(reference).map(|asset| asset.data.as_ref())
    }

    /// Shares the bytes with a renderer without holding the store lock during decoding.
    pub fn get_shared(&self, reference: &str) -> Option<Arc<[u8]>> {
        self.lookup(reference).map(|asset| asset.data.clone())
    }

    fn lookup(&self, reference: &str) -> Option<&Stored> {
        self.assets.get(reference.strip_prefix("sha256:")?)
    }

    pub fn stat(&self) -> AssetSpace {
        let reserved_bytes = self.upload.as_ref().map_or(0, |upload| upload.bytes as u64);
        AssetSpace {
            total_bytes: self.total_bytes,
            used_bytes: self.used_bytes,
            reserved_bytes,
            free_bytes: self
                .total_bytes
                .saturating_sub(self.used_bytes)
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
        let xfer = self.last_xfer.wrapping_add(1).max(1);
        let opened = self.put_with_xfer(id, bytes, format, Some(xfer))?;
        if opened.xfer.is_some() {
            self.last_xfer = xfer;
        }
        Ok(opened)
    }

    /// Uses the engine's next transfer id. An occupied bulk slot passes `None` so the
    /// store can still acknowledge a present Asset without opening a transfer.
    pub fn put_with_xfer(
        &mut self,
        id: &str,
        bytes: u64,
        format: AssetFormat,
        xfer: Option<u8>,
    ) -> Result<PutOpened, AssetReason> {
        if !valid_asset_id(id) || bytes == 0 {
            return Err(AssetReason::Args);
        }
        // Matches td_link_files.c td_link_asset_put, which refuses an oversized TDI1 with size at put.
        if bytes > self.format_limit(format)? as u64 {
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
        let xfer = xfer
            .filter(|&id| id != 0 && self.upload.is_none())
            .ok_or(AssetReason::Busy)?;
        if bytes > self.stat().free_bytes {
            return Err(AssetReason::Full);
        }
        let bytes = bytes as usize;
        let mut data = Vec::new();
        data.try_reserve_exact(bytes)
            .map_err(|_| AssetReason::Memory)?;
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

    fn format_limit(&self, format: AssetFormat) -> Result<usize, AssetReason> {
        let limit = match format {
            AssetFormat::Tdi1 => icon_pack::FILE_BYTES,
            AssetFormat::Gif => self.gif.as_ref().ok_or(AssetReason::Format)?.max_bytes,
            AssetFormat::Jpeg => {
                self.jpeg.ok_or(AssetReason::Format)?;
                self.max_asset_bytes
            }
        };
        Ok(self.max_asset_bytes.min(limit))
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
        if let Some(directory) = &self.directory {
            td_core::app_dirs::write_atomic(&directory.join(&upload.id), &upload.data)
                .map_err(|_| AssetReason::Storage)?;
        }
        let reply = AssetCommitted {
            id: upload.id.clone(),
            bytes: upload.bytes as u64,
        };
        self.used_bytes += reply.bytes;
        self.assets.insert(
            upload.id,
            Stored {
                format: upload.format,
                data: upload.data.into(),
            },
        );
        Ok(reply)
    }

    fn validate(&self, format: AssetFormat, data: &[u8]) -> Result<(), AssetReason> {
        match format {
            AssetFormat::Tdi1 if icon_pack::is_icon(data) => Ok(()),
            AssetFormat::Gif => {
                let limits = self.gif.as_ref().ok_or(AssetReason::Format)?;
                let info = inspect_normalized(data).map_err(|error| match error {
                    GifError::SourceTooLarge { .. } => AssetReason::Size,
                    _ => AssetReason::Format,
                })?;
                if info.width > limits.image.0
                    || info.height > limits.image.1
                    || info.frames > limits.max_frames
                    || usize::from(info.width) * usize::from(info.height) * info.frames
                        > limits.max_frame_pixels_total
                {
                    return Err(AssetReason::Size);
                }
                if info.min_delay_ms < limits.min_delay_ms.max(GIF_MIN_DELAY_MS) {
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
                image::load_from_memory_with_format(data, image::ImageFormat::Jpeg)
                    .map_err(|_| AssetReason::Format)?;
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
        let Entry::Occupied(asset) = self.assets.entry(id.to_owned()) else {
            return Ok(AssetDeleted { deleted: false });
        };
        if let Some(directory) = &self.directory {
            match fs::remove_file(directory.join(id)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return Err(AssetReason::Storage),
            }
        }
        self.used_bytes -= asset.remove().data.len() as u64;
        Ok(AssetDeleted { deleted: true })
    }

    /// Drops the reservation when the engine resets its bulk slot. The cached end reply
    /// stays until a new bulk transfer opens, as in the Firmware.
    pub fn abort_upload(&mut self) {
        self.upload = None;
    }

    /// Drops the reservation and the cached end reply when the engine opens another
    /// bulk transfer.
    pub fn bulk_opened(&mut self) {
        self.upload = None;
        self.last_end = None;
    }
}
