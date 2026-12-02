//! Compatibility photo routes backed by the host's legacy avatar directory.

use im_protocol::protocol::{
    input_file, input_photo, photo, photos_photo, photos_photos, user, ApiMethodId, InputFile,
    InputPhoto, Photo, PhotoEmptyCtor, PhotosDeletePhotosRequest, PhotosDeletePhotosResponse,
    PhotosGetUserPhotosRequest, PhotosGetUserPhotosResponse, PhotosPhoto, PhotosPhotoCtor,
    PhotosPhotos, PhotosPhotosCtor, PhotosUpdateProfilePhotoRequest,
    PhotosUpdateProfilePhotoResponse, PhotosUploadContactProfilePhotoRequest,
    PhotosUploadContactProfilePhotoResponse, PhotosUploadProfilePhotoRequest,
    PhotosUploadProfilePhotoResponse, User, UserEmptyCtor,
};
use im_protocol::{server::rpc::RpcHandler, ProtocolError, ProtocolResult, RpcContext};
use prost::Message;

use crate::routing::MethodMeta;

use super::{
    legacy_account::{require_legacy_caller, resolve_account},
    legacy_numeric_id,
    user_profile::extract_input_user_id,
    user_state_mutation_pending, user_state_query_pending,
};

/// The legacy account mapping and native storage used for public avatar references.
pub trait LegacyPhotoHost {
    /// Resolves a legacy protocol account through the host's connection mapping.
    fn photo_account_id(&self, protocol_user_id: i64) -> Option<i64>;

    /// Reads the avatar of an existing mapped account or returns the account lookup error.
    fn read_avatar(&self, account_id: i64) -> ProtocolResult<Option<String>>;

    /// Replaces the mapped account's stored avatar reference.
    fn replace_avatar(&self, account_id: i64, avatar: String) -> ProtocolResult<()>;
}

/// Native adapters for the five compatibility photo routes.
pub struct LegacyPhotoHandlers {
    pub update_profile: Box<dyn RpcHandler>,
    pub upload_profile: Box<dyn RpcHandler>,
    pub upload_contact: Box<dyn RpcHandler>,
    pub delete: Box<dyn RpcHandler>,
    pub get_user_photos: Box<dyn RpcHandler>,
}

impl LegacyPhotoHandlers {
    /// Returns the original method metadata in compatibility registration order.
    pub fn entries(self) -> [(MethodMeta, Box<dyn RpcHandler>); 5] {
        use ApiMethodId::*;
        [
            (
                ApiPhotosUpdateprofilephoto,
                "photos.updateProfilePhoto",
                true,
                self.update_profile,
            ),
            (
                ApiPhotosUploadprofilephoto,
                "photos.uploadProfilePhoto",
                true,
                self.upload_profile,
            ),
            (
                ApiPhotosUploadcontactprofilephoto,
                "photos.uploadContactProfilePhoto",
                true,
                self.upload_contact,
            ),
            (
                ApiPhotosDeletephotos,
                "photos.deletePhotos",
                true,
                self.delete,
            ),
            (
                ApiPhotosGetuserphotos,
                "photos.getUserPhotos",
                false,
                self.get_user_photos,
            ),
        ]
        .map(|(id, name, mutating, handler)| {
            (
                MethodMeta {
                    method_id: id as i32,
                    name: name.into(),
                    mutating,
                    requires_auth: true,
                    revoke_time_limit: None,
                },
                handler,
            )
        })
    }
}

/// Selects an existing photo ID for the caller's public avatar.
pub fn update_profile_photo(
    host: &impl LegacyPhotoHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let caller = require_legacy_caller(context, || {
        user_state_mutation_pending("photos.updateProfilePhoto")
    })?;
    let request = PhotosUpdateProfilePhotoRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let input = request
        .id
        .ok_or_else(|| invalid_photo("missing input photo"))?;
    let photo_id = input_photo_id(&input).ok_or_else(|| invalid_photo("invalid input photo"))?;
    if photo_id <= 0 {
        return Err(invalid_photo("invalid photo id"));
    }

    let result = save_photo(host, caller, &photo_id.to_string(), photo_id)?;
    Ok(PhotosUpdateProfilePhotoResponse {
        result: Some(result),
    }
    .encode_to_vec())
}

/// Stores a file or video reference as the caller's public avatar.
pub fn upload_profile_photo(
    host: &impl LegacyPhotoHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let caller = require_legacy_caller(context, || {
        user_state_mutation_pending("photos.uploadProfilePhoto")
    })?;
    let request = PhotosUploadProfilePhotoRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let file_id = upload_file_id(request.file.as_ref(), request.video.as_ref())?;
    let result = save_photo(host, caller, file_id, photo_id_from_file(file_id))?;
    Ok(PhotosUploadProfilePhotoResponse {
        result: Some(result),
    }
    .encode_to_vec())
}

/// Retains the self-target form of the contact photo method for the public avatar store.
pub fn upload_contact_profile_photo(
    host: &impl LegacyPhotoHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let caller = require_legacy_caller(context, || {
        user_state_mutation_pending("photos.uploadContactProfilePhoto")
    })?;
    let request = PhotosUploadContactProfilePhotoRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let target = request
        .user_id
        .as_ref()
        .and_then(extract_input_user_id)
        .ok_or_else(|| invalid_photo("invalid user_id"))?;
    if target != caller {
        return Err(ProtocolError::RpcError {
            code: 403,
            message: "contact avatar can only target the current account".into(),
        });
    }

    let file_id = upload_file_id(request.file.as_ref(), request.video.as_ref())?;
    let result = save_photo(host, caller, file_id, photo_id_from_file(file_id))?;
    Ok(PhotosUploadContactProfilePhotoResponse {
        result: Some(result),
    }
    .encode_to_vec())
}

/// Clears the current legacy avatar if the requested ID set includes it.
pub fn delete_photos(
    host: &impl LegacyPhotoHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let caller = require_legacy_caller(context, || {
        user_state_mutation_pending("photos.deletePhotos")
    })?;
    let request = PhotosDeletePhotosRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let mut photo_ids = request
        .id
        .iter()
        .filter_map(input_photo_id)
        .filter(|id| *id > 0)
        .collect::<Vec<_>>();
    photo_ids.sort_unstable();
    photo_ids.dedup();

    let account = resolve_account(host.photo_account_id(caller))?;
    if !photo_ids.is_empty() {
        let avatar = host.read_avatar(account)?;
        if avatar_photo_id(avatar.as_deref()).is_some_and(|id| photo_ids.binary_search(&id).is_ok())
        {
            host.replace_avatar(account, String::new())?;
        }
    }
    tracing::debug!(count = photo_ids.len(), "processed legacy avatar deletions");
    Ok(PhotosDeletePhotosResponse { result: photo_ids }.encode_to_vec())
}

/// Returns the legacy avatar as a one-item photo history page when visible at that offset.
pub fn get_user_photos(
    host: &impl LegacyPhotoHost,
    context: &RpcContext,
    params: &[u8],
) -> ProtocolResult<Vec<u8>> {
    let caller =
        require_legacy_caller(context, || user_state_query_pending("photos.getUserPhotos"))?;
    let request = PhotosGetUserPhotosRequest::decode(params)
        .map_err(|error| ProtocolError::DecodingError(error.to_string()))?;
    let target = request
        .user_id
        .as_ref()
        .and_then(extract_input_user_id)
        .unwrap_or(caller);
    let account = resolve_account(host.photo_account_id(target))?;
    let avatar = host.read_avatar(account)?;
    let photos = avatar_photo_id(avatar.as_deref())
        .filter(|id| {
            request.offset <= 0
                && request.limit > 0
                && (request.max_id <= 0 || *id <= request.max_id)
        })
        .into_iter()
        .map(empty_photo)
        .collect::<Vec<_>>();
    tracing::debug!(count = photos.len(), "read legacy avatar page");
    let result = PhotosPhotos {
        kind: Some(photos_photos::Kind::PhotosPhotos(PhotosPhotosCtor {
            photos,
            users: vec![User {
                kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id: target })),
            }],
        })),
    };
    Ok(PhotosGetUserPhotosResponse {
        result: Some(result),
    }
    .encode_to_vec())
}

/// Stores a photo reference and projects the original wire constructor.
fn save_photo(
    host: &impl LegacyPhotoHost,
    caller: i64,
    reference: &str,
    photo_id: i64,
) -> ProtocolResult<PhotosPhoto> {
    let account = resolve_account(host.photo_account_id(caller))?;
    host.replace_avatar(account, format!("photo:{reference}"))?;
    tracing::debug!("stored legacy avatar reference");
    Ok(PhotosPhoto {
        kind: Some(photos_photo::Kind::PhotosPhoto(PhotosPhotoCtor {
            photo: Some(empty_photo(photo_id)),
            users: vec![],
        })),
    })
}

/// Builds the compatibility placeholder for a stored photo ID.
fn empty_photo(id: i64) -> Photo {
    Photo {
        kind: Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id })),
    }
}

/// Returns a parameter error for a malformed legacy photo request.
fn invalid_photo(message: &'static str) -> ProtocolError {
    ProtocolError::RpcError {
        code: 400,
        message: message.into(),
    }
}

/// Extracts the concrete photo ID and ignores empty selectors.
fn input_photo_id(input: &InputPhoto) -> Option<i64> {
    match input.kind.as_ref()? {
        input_photo::Kind::InputPhoto(photo) => Some(photo.id),
        _ => None,
    }
}

/// Selects a file, then falls back to a video using the same selector rules.
fn upload_file_id<'a>(
    file: Option<&'a InputFile>,
    video: Option<&'a InputFile>,
) -> ProtocolResult<&'a str> {
    file.and_then(input_file_id)
        .or_else(|| video.and_then(input_file_id))
        .ok_or_else(|| invalid_photo("missing upload file"))
}

/// Extracts the opaque file reference from either supported upload constructor.
fn input_file_id(input: &InputFile) -> Option<&str> {
    match input.kind.as_ref()? {
        input_file::Kind::InputFile(file) => Some(&file.id),
        input_file::Kind::InputFileBig(file) => Some(&file.id),
        _ => None,
    }
}

/// Reads a legacy photo alias and treats nonpositive numeric avatars as absent.
fn avatar_photo_id(avatar: Option<&str>) -> Option<i64> {
    let file_id = avatar?.strip_prefix("photo:")?;
    match file_id.parse::<i64>() {
        Ok(id) => (id > 0).then_some(id),
        Err(_) => Some(photo_id_from_file(file_id)),
    }
}

/// Preserves positive numeric IDs and the existing 63-bit mapping for opaque files.
fn photo_id_from_file(file_id: &str) -> i64 {
    match file_id.parse::<i64>() {
        Ok(id) if id > 0 => id,
        _ => legacy_numeric_id(file_id).max(1),
    }
}
