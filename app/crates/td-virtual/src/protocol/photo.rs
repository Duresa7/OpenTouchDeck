use super::{DeckState, MutexGuard, Put, PutTarget, Reply, Transfer, refuse};
use serde::Deserialize;
use serde_json::{Value, json};
use td_link::{asset::valid_asset_id, photo::PHOTO_BYTES_MAX};

impl DeckState {
    pub(super) fn begin_photo(&mut self, request: &Value) -> Reply {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct PhotoPut<'a> {
            #[serde(rename = "m")]
            _message: &'a str,
            bytes: usize,
            sha256: &'a str,
        }
        let Ok(args) = PhotoPut::deserialize(request) else {
            return refuse("args", "Invalid request fields");
        };
        if !valid_asset_id(args.sha256) {
            return refuse("args", "Invalid request fields");
        }
        if !(1..=PHOTO_BYTES_MAX).contains(&args.bytes) {
            return refuse("size", "A picture is 1 to 131072 bytes");
        }
        let Some(entry) = self.idle.photo_entry() else {
            return refuse("idle", "The Device is awake or the photo frame is off");
        };
        let retry_ms = self.idle.retry_ms();
        if retry_ms > 0 {
            return Err(
                json!({"reason":"rate","error":"The next picture is not due yet","retry_ms":retry_ms}),
            );
        }
        if self.protocol.transfer.is_some() {
            return refuse("busy", "Another transfer is open");
        }
        let id = self.begin_upload(
            args.bytes,
            PutTarget::Photo {
                sha256: args.sha256.into(),
                entry,
            },
        );
        Ok(json!({"xfer":id}))
    }

    pub(crate) fn cancel_photo_if_needed(&mut self) {
        if let Some(Transfer::Put(Put {
            id,
            target: PutTarget::Photo { entry, .. },
            ..
        })) = &self.protocol.transfer
            && self.idle.photo_entry() != Some(*entry)
        {
            self.protocol.photo_end = Some((*id, refuse("idle", "The Device woke up")));
            self.protocol.transfer = None;
        }
    }

    pub(super) fn end_photo(deck: &mut MutexGuard<'_, Self>, request: &Value) -> Reply {
        let Some(id) = request["xfer"]
            .as_u64()
            .and_then(|id| u8::try_from(id).ok())
            .filter(|id| *id != 0)
            .filter(|_| request.as_object().is_some_and(|fields| fields.len() == 2))
        else {
            return refuse("args", "Invalid request fields");
        };
        let Some(Transfer::Put(put)) = &deck.protocol.transfer else {
            return deck.photo_end_reply(id);
        };
        if put.id != id || !matches!(put.target, PutTarget::Photo { .. }) {
            return deck.photo_end_reply(id);
        }
        if put.data.len() != put.bytes {
            return refuse("incomplete", "Bytes are still missing");
        }
        let Some(Transfer::Put(Put {
            target: PutTarget::Photo { sha256, entry },
            data,
            ..
        })) = deck.protocol.transfer.take()
        else {
            unreachable!("matched a photo upload");
        };
        let reply = Self::finish_photo(deck, data, sha256, entry);
        deck.protocol.photo_end = Some((id, reply.clone()));
        reply
    }

    fn photo_end_reply(&self, id: u8) -> Reply {
        match &self.protocol.photo_end {
            Some((done, reply)) if *done == id => reply.clone(),
            _ => refuse("state", "No picture transfer with that xfer"),
        }
    }
}
