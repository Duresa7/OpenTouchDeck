//! Virtual Device Asset protocol and limits.
//!
//! The Device keeps up to 64 MiB of encoded Assets, with the link's 1 MiB limit per
//! Asset. It accepts TDI1 icons, GIFs and JPEG covers. JPEG covers fit within 256
//! pixels per side, or the reported screen if smaller. TDI1 keeps its fixed size.
//! GIF canvases can reach the protocol's 4096-pixel screen limit in either direction
//! so the editor can use the Device's Tile geometry, including in portrait. Each GIF
//! has up to 300 frames and 8 Mi pixels (32 MiB RGBA), with the Firmware's 100 ms
//! minimum delay. Eight GIF Tiles and 8 Mi canvas pixels per Page bound concurrent
//! playback while allowing a single Tile to fill a nearly 4K screen.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Arc,
};

use parking_lot::MutexGuard;
use serde_json::{Value, json};
use td_core::{
    Layout,
    layout::{Page, TileRender},
    live::ScreenSize,
};
use td_host::{
    deck_assets::{GIF_MIN_DELAY_MS, GifLimits},
    gif_normalize::AnimLimits,
    icon_pack,
};
use td_link::{
    AnimationCapabilities, AssetFormat, AssetReason, asset::ASSET_BYTES_MAX,
    asset_store::AssetStore,
};

use crate::{
    State,
    protocol::{PutTarget, Reply, refuse},
};

const CAPACITY: u64 = 64 << 20;
const ASSET_DIR: &str = "assets";
const ICON_DIR: &str = "icons";
const IMAGE_SIDE: u16 = 256;
const GIF_SIDE: u16 = 4096;
pub(super) const GIF_FRAMES: u32 = 300;
pub(super) const GIF_PIXELS: u32 = 8 << 20;
const GIF_PAGE_TILES: u32 = 8;
const GIF_PAGE_PIXELS: u32 = 8 << 20;
const ICON_PAGE: usize = 32;
const ICON_CAPACITY: usize = 512;

pub(super) const FORMATS: [AssetFormat; 3] =
    [AssetFormat::Tdi1, AssetFormat::Gif, AssetFormat::Jpeg];
pub(super) const MAX_BYTES: u32 = ASSET_BYTES_MAX as u32;

/// Bounds for decoding one GIF into RGBA frames on the Virtual Device.
pub fn gif_decode_limits() -> GifLimits {
    GifLimits {
        max_frames: GIF_FRAMES as usize,
        max_decoded_bytes: GIF_PIXELS as usize * 4,
    }
}

pub(super) fn image_size(screen: ScreenSize) -> [u32; 2] {
    [screen.w, screen.h].map(|side| u32::from(side.min(IMAGE_SIDE)))
}

pub(super) fn animation() -> AnimationCapabilities {
    AnimationCapabilities {
        image: [u32::from(GIF_SIDE); 2],
        min_delay_ms: GIF_MIN_DELAY_MS,
        page_tiles: GIF_PAGE_TILES,
        page_pixels: GIF_PAGE_PIXELS,
    }
}

pub(super) struct Assets {
    pub store: AssetStore,
    icon_directory: Option<PathBuf>,
    icons: BTreeMap<String, Arc<[u8]>>,
}

impl Assets {
    pub fn open(storage: Option<&Path>, screen: ScreenSize) -> io::Result<Self> {
        let mut assets = Self {
            store: AssetStore::new(
                CAPACITY,
                ASSET_BYTES_MAX,
                Some(AnimLimits {
                    image: (GIF_SIDE, GIF_SIDE),
                    min_delay_ms: GIF_MIN_DELAY_MS,
                    max_frames: GIF_FRAMES as usize,
                    max_frame_pixels_total: GIF_PIXELS as usize,
                    max_bytes: ASSET_BYTES_MAX,
                }),
                Some((IMAGE_SIDE, IMAGE_SIDE)),
            ),
            icon_directory: storage.map(|path| path.join(ICON_DIR)),
            icons: BTreeMap::new(),
        };
        if let Some(storage) = storage {
            assets.store = assets.store.with_directory(storage.join(ASSET_DIR))?;
        }
        assets.store.limit_jpeg_size(screen.w, screen.h);
        if let Some(directory) = &assets.icon_directory {
            for entry in files(directory)? {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        eprintln!("Virtual Device: skipping unreadable icon entry: {error}");
                        continue;
                    }
                };
                let name = entry.file_name();
                let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".bin")) else {
                    continue;
                };
                if !valid_icon_id(id) {
                    continue;
                }
                match entry.file_type() {
                    Ok(kind) if kind.is_file() => {}
                    Ok(_) => continue,
                    Err(error) => {
                        eprintln!("Virtual Device: skipping icon {id}.bin: {error}");
                        continue;
                    }
                }
                let mut bytes = Vec::new();
                let read = File::open(entry.path()).and_then(|file| {
                    file.take(icon_pack::FILE_BYTES as u64 + 1)
                        .read_to_end(&mut bytes)
                });
                if let Err(error) = read {
                    eprintln!("Virtual Device: skipping icon {id}.bin: {error}");
                    continue;
                }
                if icon_pack::is_icon(&bytes) && icon_pack::icon_id(&bytes) == id {
                    assets.icons.insert(id.into(), bytes.into());
                    if assets.icons.len() == ICON_CAPACITY {
                        break;
                    }
                }
            }
        }
        Ok(assets)
    }

    pub fn get(&self, reference: &str) -> Option<Arc<[u8]>> {
        match reference.strip_prefix("file:") {
            Some(id) => self.icons.get(id).cloned(),
            None => self.store.get_shared(reference),
        }
    }

    pub fn list_icons(&self, request: &Value) -> Value {
        let offset = request["cursor"]
            .as_u64()
            .map_or(0, |cursor| usize::try_from(cursor).unwrap_or(usize::MAX));
        let mut keys = self.icons.keys().skip(offset);
        let ids: Vec<_> = keys.by_ref().take(ICON_PAGE).collect();
        let next = keys.next().map(|_| offset + ids.len());
        json!({"ids": ids, "next": next})
    }

    pub fn check_layout(&self, layout: &Layout) -> Result<(), AssetReason> {
        for page in &layout.pages {
            let Page::Grid { tiles, .. } = page else {
                continue;
            };
            let (mut count, mut pixels) = (0, 0);
            for tile in tiles {
                let Some(reference) = tile.asset.as_deref() else {
                    continue;
                };
                let gif = tile.render == Some(TileRender::Gif);
                let bytes = self.store.get(reference).ok_or(AssetReason::Format)?;
                let expected = if gif {
                    AssetFormat::Gif
                } else {
                    AssetFormat::Tdi1
                };
                if AssetFormat::sniff(bytes) != Some(expected) {
                    return Err(AssetReason::Format);
                }
                if gif {
                    // AssetStore validated the logical screen descriptor at commit.
                    let width = u16::from_le_bytes([bytes[6], bytes[7]]);
                    let height = u16::from_le_bytes([bytes[8], bytes[9]]);
                    count += 1;
                    pixels += u32::from(width) * u32::from(height);
                    if count > GIF_PAGE_TILES || pixels > GIF_PAGE_PIXELS {
                        return Err(AssetReason::Size);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn save_icon(&mut self, id: String, bytes: Vec<u8>) -> Result<(), &'static str> {
        if !icon_pack::is_icon(&bytes) || icon_pack::icon_id(&bytes) != id {
            return Err("Invalid TDI1 icon");
        }
        if self.icons.len() == ICON_CAPACITY && !self.icons.contains_key(&id) {
            return Err("Icon store is full");
        }
        if let Some(directory) = &self.icon_directory {
            td_core::app_dirs::write_atomic(&directory.join(format!("{id}.bin")), &bytes)
                .map_err(|_| "Could not save icon")?;
        }
        self.icons.insert(id, bytes.into());
        Ok(())
    }
}

pub(super) fn valid_icon_id(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn referenced(deck: &State, id: &str) -> bool {
    deck.slots
        .iter()
        .flatten()
        .flat_map(|stored| &stored.layout.pages)
        .filter_map(|page| match page {
            Page::Grid { tiles, .. } => Some(tiles),
            Page::Dashboard { .. } => None,
        })
        .flatten()
        .any(|tile| {
            tile.asset
                .as_deref()
                .and_then(|r| r.strip_prefix("sha256:"))
                == Some(id)
        })
}

pub(super) fn remove_saved(storage: &Path) -> io::Result<()> {
    for subdir in [ASSET_DIR, ICON_DIR] {
        let directory = storage.join(subdir);
        for entry in files(&directory)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                fs::remove_file(entry.path())?;
            }
        }
        match fs::remove_dir(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn files(directory: &Path) -> io::Result<impl Iterator<Item = io::Result<fs::DirEntry>>> {
    match fs::read_dir(directory) {
        Ok(entries) => Ok(Some(entries).into_iter().flatten()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None.into_iter().flatten()),
        Err(error) => Err(error),
    }
}

fn stat(store: &AssetStore, request: &Value) -> Result<Value, AssetReason> {
    fields(request, &[])?;
    Ok(json!(store.stat()))
}

fn list(store: &AssetStore, request: &Value) -> Result<Value, AssetReason> {
    fields(request, &["after"])?;
    let after = match request.get("after") {
        Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id.as_str()),
        _ => return Err(AssetReason::Args),
    };
    Ok(json!(store.list(after)?))
}

fn put(
    store: &mut AssetStore,
    request: &Value,
    available: Option<u8>,
) -> Result<td_link::asset::PutOpened, AssetReason> {
    let id = id(request, &["id", "bytes", "format"])?;
    let bytes = request["bytes"]
        .as_u64()
        .filter(|&n| n > 0 && n <= u64::from(u32::MAX))
        .ok_or(AssetReason::Args)?;
    let format = request["format"].as_str().ok_or(AssetReason::Args)?;
    let format = AssetFormat::parse(format).ok_or(AssetReason::Format)?;
    store.put_with_xfer(id, bytes, format, available)
}

fn xfer(request: &Value) -> Result<u8, AssetReason> {
    fields(request, &["xfer"])?;
    request["xfer"]
        .as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .filter(|&n| n > 0)
        .ok_or(AssetReason::Args)
}

fn id<'a>(request: &'a Value, keys: &[&str]) -> Result<&'a str, AssetReason> {
    fields(request, keys)?;
    request["id"]
        .as_str()
        .filter(|id| td_link::asset::valid_asset_id(id))
        .ok_or(AssetReason::Args)
}

fn fields(request: &Value, keys: &[&str]) -> Result<(), AssetReason> {
    if request.as_object().is_some_and(|request| {
        request
            .keys()
            .all(|key| key == "m" || keys.contains(&key.as_str()))
    }) {
        Ok(())
    } else {
        Err(AssetReason::Args)
    }
}

impl State {
    pub(super) fn asset_request(
        deck: &mut MutexGuard<'_, Self>,
        message: &str,
        request: &Value,
    ) -> Reply {
        let result = Self::asset_fields(deck, message, request);
        match result {
            Ok(fields) => Ok(fields),
            Err(reason) => {
                use AssetReason::*;
                let error = match (message, &reason) {
                    (_, Args) => "Invalid request fields",
                    (_, Unsupported) => "Unsupported request",
                    ("v2.asset.put", Size) => "Asset too large",
                    ("v2.asset.put", Busy) => "Another transfer is open",
                    ("v2.asset.put", Full) => "Not enough free space",
                    ("v2.asset.put", Format) => {
                        if request["id"].as_str().is_some_and(|id| {
                            deck.assets
                                .lock()
                                .store
                                .get(&format!("sha256:{id}"))
                                .is_some()
                        }) {
                            "Asset differs from the stored one"
                        } else {
                            "Unsupported Asset format"
                        }
                    }
                    ("v2.asset.end", Incomplete) => "Bytes are still missing",
                    ("v2.asset.end", State) => "No Asset transfer with that xfer",
                    ("v2.asset.end", _) => "Asset not stored",
                    ("v2.asset.delete", Busy) => "The Asset is being uploaded",
                    ("v2.asset.delete", InUse) => "A stored Layout uses the Asset",
                    ("v2.asset.delete", _) => "Asset not deleted",
                    _ => "Storage unavailable",
                };
                refuse(reason.name(), error)
            }
        }
    }

    fn asset_fields(
        deck: &mut MutexGuard<'_, Self>,
        message: &str,
        request: &Value,
    ) -> Result<Value, AssetReason> {
        let assets = deck.assets.clone();
        match message {
            "v2.asset.stat" => stat(&assets.lock().store, request),
            "v2.asset.list" => list(&assets.lock().store, request),
            "v2.asset.put" => {
                let opened = put(
                    &mut assets.lock().store,
                    request,
                    deck.protocol.available_xfer(),
                )?;
                if let Some(xfer) = opened.xfer {
                    // AssetStore already reserved the transfer id and owns its buffer.
                    let id = deck.begin_upload(0, PutTarget::Asset);
                    debug_assert_eq!(id, xfer);
                }
                Ok(json!(opened))
            }
            "v2.asset.end" => {
                let id = xfer(request)?;
                let result = MutexGuard::unlocked(deck, || assets.lock().store.end(id));
                if result != Err(AssetReason::Incomplete)
                    && deck.protocol.finish_asset(id)
                    && result.is_ok()
                {
                    deck.view.send_modify(|_| {});
                }
                Ok(json!(result?))
            }
            "v2.asset.delete" => {
                let id = id(request, &["id"])?;
                let in_use = referenced(deck, id);
                let deleted =
                    MutexGuard::unlocked(deck, || assets.lock().store.delete(id, in_use))?;
                if deleted.deleted {
                    deck.view.send_modify(|_| {});
                }
                Ok(json!(deleted))
            }
            _ => Err(AssetReason::Unsupported),
        }
    }
}
