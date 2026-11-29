//! Updates 计算层基础逻辑。

pub mod get_channel_difference;
pub mod get_difference;
pub mod get_state;
pub mod push_builder;
pub mod realtime_push;

use im_protocol::error::{ProtocolError, ProtocolResult};
use im_protocol::protocol::{
    dialog, peer, peer_notify_settings, updates_channel_difference, updates_difference,
    updates_state, Dialog, DialogCtor, Peer, PeerChannelCtor, PeerNotifySettings,
    PeerNotifySettingsCtor, UkUpdate, UpdatesChannelDifference, UpdatesChannelDifferenceCtor,
    UpdatesChannelDifferenceEmptyCtor, UpdatesChannelDifferenceTooLongCtor, UpdatesDifference,
    UpdatesDifferenceCtor, UpdatesDifferenceEmptyCtor, UpdatesDifferenceSliceCtor,
    UpdatesDifferenceTooLongCtor, UpdatesGetDifferenceRequest, UpdatesState, UpdatesStateCtor,
};

/// `updates.getDifference` 入参基础校验。
pub fn validate_get_difference_request(
    request: &UpdatesGetDifferenceRequest,
) -> ProtocolResult<()> {
    if request.pts < 0 || request.qts < 0 || request.date < 0 {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "PERSISTENT_TIMESTAMP_INVALID".to_string(),
        });
    }
    if request.pts_limit.is_some_and(|value| value < 0)
        || request.pts_total_limit.is_some_and(|value| value < 0)
        || request.qts_limit.is_some_and(|value| value < 0)
    {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "LIMIT_INVALID".to_string(),
        });
    }

    Ok(())
}

/// 校验客户端请求的 `pts/qts/date` 未超前于服务端状态。
pub fn validate_get_difference_bounds(
    request: &UpdatesGetDifferenceRequest,
    current_pts: i64,
    current_qts: i64,
    current_date: i64,
) -> ProtocolResult<()> {
    if request.date as i64 > current_date
        || request.pts as i64 > current_pts
        || request.qts as i64 > current_qts
    {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "PERSISTENT_TIMESTAMP_INVALID".to_string(),
        });
    }

    Ok(())
}

/// 校验 `updates.getChannelDifference` 的 `requested_pts` 未超前于服务端状态。
pub fn validate_get_channel_difference_bounds(
    requested_pts: i64,
    current_pts: i64,
) -> ProtocolResult<()> {
    if requested_pts > current_pts {
        return Err(ProtocolError::RpcError {
            code: 400,
            message: "PERSISTENT_TIMESTAMP_INVALID".to_string(),
        });
    }

    Ok(())
}

/// 判断 QTS 方向是否超过请求 limit。
pub fn is_qts_limit_exceeded(current_qts: i64, requested_qts: i64, qts_limit: Option<i32>) -> bool {
    requested_qts < current_qts
        && qts_limit
            .filter(|limit| *limit > 0)
            .map(|limit| current_qts.saturating_sub(requested_qts) > limit as i64)
            .unwrap_or(false)
}

/// 将可选 limit 归一化为 `usize`，非正值视为无限制。
pub fn positive_limit_or_unbounded(limit: Option<i32>) -> usize {
    limit
        .and_then(|value| (value > 0).then_some(value as usize))
        .unwrap_or(usize::MAX)
}

/// 将 channelDifference 的 limit 归一化，非正值回退默认 `100`。
pub fn normalize_channel_difference_limit(limit: i32) -> usize {
    if limit <= 0 {
        100_usize
    } else {
        limit as usize
    }
}

/// 判断 QTS 更新切片是否应直接返回 `TooLong`。
pub fn should_return_too_long_for_qts_slice(
    earliest_qts: Option<i64>,
    has_gap: bool,
    requested_qts: i64,
) -> bool {
    should_return_too_long_for_qts_slice_with_first_count(
        earliest_qts,
        None,
        has_gap,
        requested_qts,
    )
}

/// 判断 QTS 更新切片是否应直接返回 `TooLong`。
///
/// 当首条更新的 `qts_count > 1` 时，`earliest_qts` 可以大于 `requested_qts + 1`，
/// 只要该更新覆盖的区间起点不晚于客户端水位，就不是空洞。
pub fn should_return_too_long_for_qts_slice_with_first_count(
    earliest_qts: Option<i64>,
    first_qts_count: Option<i32>,
    has_gap: bool,
    requested_qts: i64,
) -> bool {
    let first_count = first_qts_count.map(normalize_update_count).unwrap_or(1);
    let qts_too_long = earliest_qts
        .map(|qts| qts.saturating_sub(first_count) > requested_qts)
        .unwrap_or(false);
    qts_too_long || has_gap
}

fn should_return_too_long_for_pts_slice_with_first_count(
    updates_len: usize,
    earliest_pts: Option<i64>,
    first_pts_count: Option<i32>,
    has_gap: bool,
    requested_pts: i64,
    total_limit_exceeded: bool,
    qts_limit_exceeded: bool,
) -> bool {
    let first_count = first_pts_count.map(normalize_update_count).unwrap_or(1);
    let pts_too_long = earliest_pts
        .map(|pts| pts.saturating_sub(first_count) > requested_pts)
        .unwrap_or(true);
    updates_len == 0 || pts_too_long || has_gap || total_limit_exceeded || qts_limit_exceeded
}

/// 判断 PTS 更新切片是否应直接返回 `TooLong`。
pub fn should_return_too_long_for_pts_slice(
    updates_len: usize,
    earliest_pts: Option<i64>,
    has_gap: bool,
    requested_pts: i64,
    total_limit_exceeded: bool,
    qts_limit_exceeded: bool,
) -> bool {
    should_return_too_long_for_pts_slice_with_first_count(
        updates_len,
        earliest_pts,
        None,
        has_gap,
        requested_pts,
        total_limit_exceeded,
        qts_limit_exceeded,
    )
}

/// 按请求 limit 截断更新并返回 `(updates, has_more)`。
pub fn truncate_updates_by_limit<T>(updates: Vec<T>, limit: Option<i32>) -> (Vec<T>, bool) {
    let normalized_limit = positive_limit_or_unbounded(limit);
    truncate_updates_to_count_limit(updates, normalized_limit)
}

/// 按已归一化的数量 limit 截断更新并返回 `(updates, has_more)`。
pub fn truncate_updates_to_count_limit<T>(mut updates: Vec<T>, limit: usize) -> (Vec<T>, bool) {
    let has_more = updates.len() > limit;
    if has_more {
        updates.truncate(limit);
    }
    (updates, has_more)
}

fn normalize_update_count(count: i32) -> i64 {
    if count > 0 {
        count as i64
    } else {
        1
    }
}

fn normalized_update_counts(update_count_len: usize, update_counts: Vec<i32>) -> Vec<i64> {
    if update_counts.len() == update_count_len {
        update_counts
            .into_iter()
            .map(normalize_update_count)
            .collect()
    } else {
        vec![1; update_count_len]
    }
}

fn total_update_count(update_len: usize, update_counts: Vec<i32>) -> i64 {
    normalized_update_counts(update_len, update_counts)
        .into_iter()
        .sum()
}

fn truncate_updates_by_count_limit<T>(
    mut updates: Vec<T>,
    update_counts: Vec<i32>,
    limit: Option<i32>,
) -> (Vec<T>, i64, bool) {
    let normalized_limit = limit
        .and_then(|value| (value > 0).then_some(value as i64))
        .unwrap_or(i64::MAX);
    let counts = normalized_update_counts(updates.len(), update_counts);

    let mut consumed = 0_i64;
    let mut keep_len = 0_usize;
    let mut has_more = false;
    for count in counts {
        if consumed.saturating_add(count) > normalized_limit {
            has_more = true;
            if keep_len == 0 && !updates.is_empty() {
                consumed = consumed.saturating_add(count);
                keep_len = 1;
            }
            break;
        }
        consumed = consumed.saturating_add(count);
        keep_len += 1;
    }

    if keep_len < updates.len() {
        has_more = true;
        updates.truncate(keep_len);
    }
    (updates, consumed, has_more)
}

/// 判断 Channel 更新切片是否应直接返回 `TooLong`。
pub fn should_return_too_long_for_channel_slice(
    updates_len: usize,
    earliest_pts: Option<i64>,
    has_gap: bool,
    requested_pts: i64,
) -> bool {
    should_return_too_long_for_channel_slice_with_first_count(
        updates_len,
        earliest_pts,
        None,
        has_gap,
        requested_pts,
    )
}

fn should_return_too_long_for_channel_slice_with_first_count(
    updates_len: usize,
    earliest_pts: Option<i64>,
    first_pts_count: Option<i32>,
    has_gap: bool,
    requested_pts: i64,
) -> bool {
    let first_count = first_pts_count.map(normalize_update_count).unwrap_or(1);
    let pts_too_long = earliest_pts
        .map(|pts| pts.saturating_sub(first_count) > requested_pts)
        .unwrap_or(true);
    updates_len == 0 || pts_too_long || has_gap
}

/// 构建 `UpdatesChannelDifferenceEmpty` 响应。
pub fn build_channel_difference_empty(current_pts: i64) -> UpdatesChannelDifference {
    UpdatesChannelDifference {
        kind: Some(
            updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(
                UpdatesChannelDifferenceEmptyCtor {
                    r#final: Some(true),
                    pts: clamp_i64_to_i32(current_pts),
                    timeout: build_channel_difference_timeout(true),
                },
            ),
        ),
    }
}

/// 构建 `UpdatesChannelDifferenceTooLong` 响应。
pub fn build_channel_difference_too_long(
    app_id: i64,
    channel_id: i64,
    current_pts: i64,
) -> UpdatesChannelDifference {
    UpdatesChannelDifference {
        kind: Some(
            updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(
                UpdatesChannelDifferenceTooLongCtor {
                    r#final: Some(true),
                    timeout: build_channel_difference_timeout(true),
                    dialog: Some(build_channel_dialog(app_id, channel_id, current_pts)),
                    messages: Vec::new(),
                    chats: Vec::new(),
                    users: Vec::new(),
                },
            ),
        ),
    }
}

/// 构建 `UpdatesChannelDifference` 响应。
pub fn build_channel_difference_updates(
    requested_pts: i64,
    current_pts: i64,
    other_updates: Vec<UkUpdate>,
    has_more: bool,
) -> UpdatesChannelDifference {
    let consumed_count = other_updates.len() as i64;
    build_channel_difference_updates_with_consumed_count(
        requested_pts,
        current_pts,
        other_updates,
        consumed_count,
        has_more,
    )
}

fn build_channel_difference_updates_with_consumed_count(
    requested_pts: i64,
    current_pts: i64,
    other_updates: Vec<UkUpdate>,
    consumed_count: i64,
    has_more: bool,
) -> UpdatesChannelDifference {
    let is_final = !has_more;
    let response_pts = if has_more {
        requested_pts.saturating_add(consumed_count)
    } else {
        current_pts
    };
    UpdatesChannelDifference {
        kind: Some(updates_channel_difference::Kind::UpdatesChannelDifference(
            UpdatesChannelDifferenceCtor {
                r#final: Some(is_final),
                pts: clamp_i64_to_i32(response_pts),
                timeout: build_channel_difference_timeout(is_final),
                new_messages: Vec::new(),
                other_updates,
                chats: Vec::new(),
                users: Vec::new(),
            },
        )),
    }
}

fn build_channel_difference_timeout(is_final: bool) -> Option<i32> {
    if is_final {
        Some(1)
    } else {
        None
    }
}

/// 基于 channel 切片构建 getChannelDifference 响应（TooLong/Difference）。
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub fn build_channel_difference_from_slice(
    app_id: i64,
    channel_id: i64,
    requested_pts: i64,
    current_pts: i64,
    limit: i32,
    earliest_pts: Option<i64>,
    has_gap: bool,
    updates: Vec<UkUpdate>,
) -> UpdatesChannelDifference {
    build_channel_difference_from_slice_with_counts(
        app_id,
        channel_id,
        requested_pts,
        current_pts,
        limit,
        earliest_pts,
        has_gap,
        updates,
        Vec::new(),
    )
}

// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
fn build_channel_difference_from_slice_with_counts(
    app_id: i64,
    channel_id: i64,
    requested_pts: i64,
    current_pts: i64,
    limit: i32,
    earliest_pts: Option<i64>,
    has_gap: bool,
    updates: Vec<UkUpdate>,
    update_counts: Vec<i32>,
) -> UpdatesChannelDifference {
    let normalized_limit = normalize_channel_difference_limit(limit);
    let first_pts_count = update_counts.first().copied();
    if should_return_too_long_for_channel_slice_with_first_count(
        updates.len(),
        earliest_pts,
        first_pts_count,
        has_gap,
        requested_pts,
    ) {
        build_channel_difference_too_long(app_id, channel_id, current_pts)
    } else {
        let (other_updates, consumed_count, has_more) =
            truncate_updates_by_count_limit(updates, update_counts, Some(normalized_limit as i32));
        build_channel_difference_updates_with_consumed_count(
            requested_pts,
            current_pts,
            other_updates,
            consumed_count,
            has_more,
        )
    }
}

/// `updates.getChannelDifference` 分支路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GetChannelDifferencePath {
    /// 服务端无增量可返回。
    Empty,
    /// 读取 channel 切片并构造响应。
    Slice,
}

/// channelDifference 切片输入。
#[derive(Debug)]
pub struct ChannelDifferenceSlice {
    pub earliest_pts: Option<i64>,
    pub has_gap: bool,
    pub updates: Vec<UkUpdate>,
    pub update_counts: Vec<i32>,
}

/// 从外部拉取得到的原始切片字段。
#[derive(Debug)]
pub struct FetchedSliceFields {
    pub earliest_pts: Option<i64>,
    pub has_gap: bool,
    pub updates: Vec<UkUpdate>,
    pub update_counts: Vec<i32>,
}

/// 构造原始切片字段对象。
pub fn build_fetched_slice_fields(
    earliest_pts: Option<i64>,
    has_gap: bool,
    updates: Vec<UkUpdate>,
) -> FetchedSliceFields {
    let update_counts = vec![1; updates.len()];
    build_fetched_slice_fields_with_counts(earliest_pts, has_gap, updates, update_counts)
}

/// 构造带 per-update count 的原始切片字段对象。
pub fn build_fetched_slice_fields_with_counts(
    earliest_pts: Option<i64>,
    has_gap: bool,
    updates: Vec<UkUpdate>,
    update_counts: Vec<i32>,
) -> FetchedSliceFields {
    FetchedSliceFields {
        earliest_pts,
        has_gap,
        updates,
        update_counts,
    }
}

/// 构造 channelDifference 切片输入。
pub fn build_channel_difference_slice(
    earliest_pts: Option<i64>,
    has_gap: bool,
    updates: Vec<UkUpdate>,
) -> ChannelDifferenceSlice {
    ChannelDifferenceSlice {
        earliest_pts,
        has_gap,
        update_counts: vec![1; updates.len()],
        updates,
    }
}

/// 将原始切片字段转换为 channelDifference 切片输入。
pub fn build_channel_difference_slice_from_fetched_fields(
    fields: FetchedSliceFields,
) -> ChannelDifferenceSlice {
    ChannelDifferenceSlice {
        earliest_pts: fields.earliest_pts,
        has_gap: fields.has_gap,
        updates: fields.updates,
        update_counts: fields.update_counts,
    }
}

/// getChannelDifference 响应构造上下文。
#[derive(Debug, Clone, Copy)]
pub struct ChannelDifferenceBuildContext {
    pub app_id: i64,
    pub channel_id: i64,
    pub requested_pts: i64,
    pub current_pts: i64,
    pub limit: i32,
}

/// 构造 getChannelDifference 响应上下文。
pub fn build_channel_difference_context(
    app_id: i64,
    channel_id: i64,
    requested_pts: i64,
    current_pts: i64,
    limit: i32,
) -> ChannelDifferenceBuildContext {
    ChannelDifferenceBuildContext {
        app_id,
        channel_id,
        requested_pts,
        current_pts,
        limit,
    }
}

/// getChannelDifference 判定上下文。
#[derive(Debug, Clone, Copy)]
pub struct ChannelDifferenceCheckContext {
    pub requested_pts: i64,
    pub current_pts: i64,
}

/// 构造 getChannelDifference 判定上下文。
pub fn build_channel_difference_check_context(
    requested_pts: i64,
    current_pts: i64,
) -> ChannelDifferenceCheckContext {
    ChannelDifferenceCheckContext {
        requested_pts,
        current_pts,
    }
}

/// 从 `ChannelDifferenceBuildContext` 提取判定上下文。
pub fn build_channel_difference_check_context_from_build_context(
    context: ChannelDifferenceBuildContext,
) -> ChannelDifferenceCheckContext {
    build_channel_difference_check_context(context.requested_pts, context.current_pts)
}

/// getChannelDifference 的切片拉取策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelDifferenceSliceFetchPlan {
    None,
    Slice { from_pts: i64 },
}

/// getChannelDifference 经校验后的执行计划（路径 + 切片拉取策略）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedChannelDifferencePlan {
    pub path: GetChannelDifferencePath,
    pub fetch_plan: ChannelDifferenceSliceFetchPlan,
}

/// 判定 getChannelDifference 应走的分支路径。
pub fn decide_get_channel_difference_path(
    requested_pts: i64,
    current_pts: i64,
) -> GetChannelDifferencePath {
    if requested_pts >= current_pts {
        GetChannelDifferencePath::Empty
    } else {
        GetChannelDifferencePath::Slice
    }
}

/// 在完成边界校验后判定 getChannelDifference 路径。
pub fn decide_get_channel_difference_path_checked(
    requested_pts: i64,
    current_pts: i64,
) -> ProtocolResult<GetChannelDifferencePath> {
    validate_get_channel_difference_bounds(requested_pts, current_pts)?;
    Ok(decide_get_channel_difference_path(
        requested_pts,
        current_pts,
    ))
}

/// 基于 context 在完成边界校验后判定 getChannelDifference 路径。
pub fn decide_get_channel_difference_path_checked_with_context(
    context: ChannelDifferenceCheckContext,
) -> ProtocolResult<GetChannelDifferencePath> {
    decide_get_channel_difference_path_checked(context.requested_pts, context.current_pts)
}

/// 基于路径决定 manager 应拉取的 channel 切片起始位点。
pub fn decide_channel_difference_slice_fetch_plan(
    path: GetChannelDifferencePath,
    requested_pts: i64,
) -> ChannelDifferenceSliceFetchPlan {
    match path {
        GetChannelDifferencePath::Empty => ChannelDifferenceSliceFetchPlan::None,
        GetChannelDifferencePath::Slice => ChannelDifferenceSliceFetchPlan::Slice {
            from_pts: requested_pts,
        },
    }
}

/// 基于路径构造 getChannelDifference 的 checked 执行计划。
pub fn build_checked_channel_difference_plan(
    path: GetChannelDifferencePath,
    requested_pts: i64,
) -> CheckedChannelDifferencePlan {
    CheckedChannelDifferencePlan {
        path,
        fetch_plan: decide_channel_difference_slice_fetch_plan(path, requested_pts),
    }
}

/// 按 channel fetch plan 执行切片拉取并转换为统一输入。
pub fn materialize_channel_slice_from_fetch_plan<F>(
    fetch_plan: ChannelDifferenceSliceFetchPlan,
    fetch_slice: F,
) -> Option<ChannelDifferenceSlice>
where
    F: FnOnce(i64) -> ChannelDifferenceSlice,
{
    match fetch_plan {
        ChannelDifferenceSliceFetchPlan::None => None,
        ChannelDifferenceSliceFetchPlan::Slice { from_pts } => Some(fetch_slice(from_pts)),
    }
}

/// 执行 getChannelDifference checked 计划并构造响应。
pub fn execute_channel_difference_plan<F>(
    plan: CheckedChannelDifferencePlan,
    context: ChannelDifferenceBuildContext,
    fetch_slice: F,
) -> UpdatesChannelDifference
where
    F: FnOnce(i64) -> ChannelDifferenceSlice,
{
    let slice = materialize_channel_slice_from_fetch_plan(plan.fetch_plan, fetch_slice);
    build_channel_difference_for_path(plan.path, context, slice)
}

/// 基于 fetched fields 执行 getChannelDifference checked 计划并构造响应。
pub fn execute_channel_difference_plan_with_fetched_fields<F>(
    plan: CheckedChannelDifferencePlan,
    context: ChannelDifferenceBuildContext,
    fetch_slice: F,
) -> UpdatesChannelDifference
where
    F: FnOnce(i64) -> FetchedSliceFields,
{
    execute_channel_difference_plan(plan, context, |from_pts| {
        build_channel_difference_slice_from_fetched_fields(fetch_slice(from_pts))
    })
}

/// 在完成边界校验后，执行 getChannelDifference 计划并构造响应。
pub fn execute_channel_difference_plan_checked<F>(
    context: ChannelDifferenceBuildContext,
    fetch_slice: F,
) -> ProtocolResult<UpdatesChannelDifference>
where
    F: FnOnce(i64) -> FetchedSliceFields,
{
    let plan = decide_channel_difference_plan_checked_with_context(context)?;
    Ok(execute_channel_difference_plan_with_fetched_fields(
        plan,
        context,
        fetch_slice,
    ))
}

/// 在完成边界校验后生成 getChannelDifference 执行计划。
pub fn decide_channel_difference_plan_checked(
    requested_pts: i64,
    current_pts: i64,
) -> ProtocolResult<CheckedChannelDifferencePlan> {
    let path = decide_get_channel_difference_path_checked_with_context(
        build_channel_difference_check_context(requested_pts, current_pts),
    )?;
    Ok(build_checked_channel_difference_plan(path, requested_pts))
}

/// 基于 check-context 在完成边界校验后生成 getChannelDifference 执行计划。
pub fn decide_channel_difference_plan_checked_with_check_context(
    context: ChannelDifferenceCheckContext,
) -> ProtocolResult<CheckedChannelDifferencePlan> {
    decide_channel_difference_plan_checked(context.requested_pts, context.current_pts)
}

/// 基于 context 在完成边界校验后生成 getChannelDifference 执行计划。
pub fn decide_channel_difference_plan_checked_with_context(
    context: ChannelDifferenceBuildContext,
) -> ProtocolResult<CheckedChannelDifferencePlan> {
    let check_context = build_channel_difference_check_context_from_build_context(context);
    decide_channel_difference_plan_checked_with_check_context(check_context)
}

/// 基于路径构建 getChannelDifference 响应。
pub fn build_channel_difference_for_path(
    path: GetChannelDifferencePath,
    context: ChannelDifferenceBuildContext,
    slice: Option<ChannelDifferenceSlice>,
) -> UpdatesChannelDifference {
    match path {
        GetChannelDifferencePath::Empty => build_channel_difference_empty(context.current_pts),
        GetChannelDifferencePath::Slice => {
            let slice = match slice {
                Some(value) => value,
                None => {
                    return build_channel_difference_too_long(
                        context.app_id,
                        context.channel_id,
                        context.current_pts,
                    );
                }
            };
            build_channel_difference_from_slice_with_counts(
                context.app_id,
                context.channel_id,
                context.requested_pts,
                context.current_pts,
                context.limit,
                slice.earliest_pts,
                slice.has_gap,
                slice.updates,
                slice.update_counts,
            )
        }
    }
}

/// 构建 `UpdatesState` 响应片段。
pub fn build_updates_state(pts: i64, qts: i64, date: i64, seq: i64) -> UpdatesState {
    UpdatesState {
        kind: Some(updates_state::Kind::UpdatesState(UpdatesStateCtor {
            pts: clamp_i64_to_i32(pts),
            qts: clamp_i64_to_i32(qts),
            date: clamp_i64_to_i32(date),
            seq: clamp_i64_to_i32(seq),
            unread_count: 0,
            ..Default::default()
        })),
    }
}

/// 构建 `UpdatesDifferenceEmpty` 响应。
pub fn build_updates_difference_empty(current_date: i64, current_seq: i64) -> UpdatesDifference {
    UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifferenceEmpty(
            UpdatesDifferenceEmptyCtor {
                date: clamp_i64_to_i32(current_date),
                seq: clamp_i64_to_i32(current_seq),
            },
        )),
    }
}

/// 构建 `UpdatesDifferenceTooLong` 响应。
pub fn build_updates_difference_too_long(current_pts: i64) -> UpdatesDifference {
    UpdatesDifference {
        kind: Some(updates_difference::Kind::UpdatesDifferenceTooLong(
            UpdatesDifferenceTooLongCtor {
                pts: clamp_i64_to_i32(current_pts),
                ..Default::default()
            },
        )),
    }
}

/// 根据 `has_more` 构建 `UpdatesDifferenceSlice` 或 `UpdatesDifference` 响应。
pub fn build_updates_difference_with_updates(
    other_updates: Vec<UkUpdate>,
    state: UpdatesState,
    has_more: bool,
) -> UpdatesDifference {
    if has_more {
        UpdatesDifference {
            kind: Some(updates_difference::Kind::UpdatesDifferenceSlice(
                UpdatesDifferenceSliceCtor {
                    new_messages: Vec::new(),
                    new_encrypted_messages: Vec::new(),
                    other_updates,
                    chats: Vec::new(),
                    users: Vec::new(),
                    intermediate_state: Some(state),
                    ..Default::default()
                },
            )),
        }
    } else {
        UpdatesDifference {
            kind: Some(updates_difference::Kind::UpdatesDifference(
                UpdatesDifferenceCtor {
                    new_messages: Vec::new(),
                    new_encrypted_messages: Vec::new(),
                    other_updates,
                    chats: Vec::new(),
                    users: Vec::new(),
                    state: Some(state),
                    ..Default::default()
                },
            )),
        }
    }
}

/// 判断 getDifference 是否应返回 `UpdatesDifferenceEmpty`。
pub fn should_return_difference_empty(
    requested_pts: i64,
    current_pts: i64,
    qts_behind: bool,
) -> bool {
    requested_pts >= current_pts && !qts_behind
}

/// `updates.getDifference` 分支路径。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GetDifferencePath {
    /// 服务端无增量可返回。
    Empty,
    /// 仅需读取 QTS 方向增量。
    QtsSlice,
    /// 需读取 PTS 方向增量。
    PtsSlice {
        /// QTS 方向是否已经超过客户端请求上限。
        qts_limit_exceeded: bool,
    },
}

/// getDifference 经校验后的路径决策结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedDifferencePath {
    pub requested_pts: i64,
    pub requested_qts: i64,
    pub qts_limit: Option<i32>,
    pub pts_limit: Option<i32>,
    pub pts_total_limit: Option<i32>,
    pub path: GetDifferencePath,
}

/// getDifference 切片输入。
#[derive(Debug)]
pub struct DifferenceSlice {
    pub earliest_pts: Option<i64>,
    pub has_gap: bool,
    pub updates: Vec<UkUpdate>,
    pub update_counts: Vec<i32>,
}

/// 构造 getDifference 切片输入。
pub fn build_difference_slice(
    earliest_pts: Option<i64>,
    has_gap: bool,
    updates: Vec<UkUpdate>,
) -> DifferenceSlice {
    let update_counts = vec![1; updates.len()];
    build_difference_slice_with_counts(earliest_pts, has_gap, updates, update_counts)
}

/// 构造带 per-update count 的 getDifference 切片输入。
pub fn build_difference_slice_with_counts(
    earliest_pts: Option<i64>,
    has_gap: bool,
    updates: Vec<UkUpdate>,
    update_counts: Vec<i32>,
) -> DifferenceSlice {
    DifferenceSlice {
        earliest_pts,
        has_gap,
        updates,
        update_counts,
    }
}

/// 将原始切片字段转换为 getDifference 切片输入。
pub fn build_difference_slice_from_fetched_fields(fields: FetchedSliceFields) -> DifferenceSlice {
    build_difference_slice_with_counts(
        fields.earliest_pts,
        fields.has_gap,
        fields.updates,
        fields.update_counts,
    )
}

/// getDifference 路径绑定的切片输入。
#[derive(Debug)]
pub enum DifferencePathSlice {
    Qts(DifferenceSlice),
    Pts(DifferenceSlice),
}

/// getDifference 响应构造上下文。
#[derive(Debug, Clone, Copy)]
pub struct DifferenceBuildContext {
    pub current_pts: i64,
    pub current_qts: i64,
    pub date: i64,
    pub seq: i64,
}

/// 构造 getDifference 响应上下文。
pub fn build_difference_context(
    current_pts: i64,
    current_qts: i64,
    date: i64,
    seq: i64,
) -> DifferenceBuildContext {
    DifferenceBuildContext {
        current_pts,
        current_qts,
        date,
        seq,
    }
}

/// getDifference 判定上下文。
#[derive(Debug, Clone, Copy)]
pub struct DifferenceCheckContext {
    pub current_pts: i64,
    pub current_qts: i64,
    pub current_date: i64,
}

/// 构造 getDifference 判定上下文。
pub fn build_difference_check_context(
    current_pts: i64,
    current_qts: i64,
    current_date: i64,
) -> DifferenceCheckContext {
    DifferenceCheckContext {
        current_pts,
        current_qts,
        current_date,
    }
}

/// 从 `DifferenceBuildContext` 提取判定上下文。
pub fn build_difference_check_context_from_build_context(
    context: DifferenceBuildContext,
) -> DifferenceCheckContext {
    build_difference_check_context(context.current_pts, context.current_qts, context.date)
}

/// getDifference 的切片拉取策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DifferenceSliceFetchPlan {
    None,
    Qts { from_qts: i64 },
    Pts { from_pts: i64 },
}

/// getDifference 经校验后的执行计划（checked-path + 切片拉取策略）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedDifferencePlan {
    pub checked_path: CheckedDifferencePath,
    pub fetch_plan: DifferenceSliceFetchPlan,
}

/// 判定 getDifference 应走的分支路径。
pub fn decide_get_difference_path(
    requested_pts: i64,
    current_pts: i64,
    requested_qts: i64,
    current_qts: i64,
    qts_limit: Option<i32>,
) -> GetDifferencePath {
    let qts_behind = requested_qts < current_qts;
    if should_return_difference_empty(requested_pts, current_pts, qts_behind) {
        GetDifferencePath::Empty
    } else if requested_pts >= current_pts {
        GetDifferencePath::QtsSlice
    } else {
        GetDifferencePath::PtsSlice {
            qts_limit_exceeded: is_qts_limit_exceeded(current_qts, requested_qts, qts_limit),
        }
    }
}

/// 在完成请求/边界校验后判定 getDifference 路径。
pub fn decide_get_difference_path_checked(
    request: &UpdatesGetDifferenceRequest,
    current_pts: i64,
    current_qts: i64,
    current_date: i64,
) -> ProtocolResult<CheckedDifferencePath> {
    validate_get_difference_request(request)?;
    validate_get_difference_bounds(request, current_pts, current_qts, current_date)?;

    let requested_pts = request.pts as i64;
    let requested_qts = request.qts as i64;
    let path = decide_get_difference_path(
        requested_pts,
        current_pts,
        requested_qts,
        current_qts,
        request.qts_limit,
    );
    Ok(CheckedDifferencePath {
        requested_pts,
        requested_qts,
        qts_limit: request.qts_limit,
        pts_limit: request.pts_limit,
        pts_total_limit: request.pts_total_limit,
        path,
    })
}

/// 基于 context 在完成请求/边界校验后判定 getDifference 路径。
pub fn decide_get_difference_path_checked_with_context(
    request: &UpdatesGetDifferenceRequest,
    context: DifferenceCheckContext,
) -> ProtocolResult<CheckedDifferencePath> {
    decide_get_difference_path_checked(
        request,
        context.current_pts,
        context.current_qts,
        context.current_date,
    )
}

/// 基于 checked path 决定 manager 应拉取的切片类型与起始位点。
pub fn decide_difference_slice_fetch_plan(
    checked_path: CheckedDifferencePath,
) -> DifferenceSliceFetchPlan {
    match checked_path.path {
        GetDifferencePath::Empty => DifferenceSliceFetchPlan::None,
        GetDifferencePath::QtsSlice => DifferenceSliceFetchPlan::Qts {
            from_qts: checked_path.requested_qts,
        },
        GetDifferencePath::PtsSlice { .. } => DifferenceSliceFetchPlan::Pts {
            from_pts: checked_path.requested_pts,
        },
    }
}

/// 基于 checked path 构造 getDifference 的 checked 执行计划。
pub fn build_checked_difference_plan(checked_path: CheckedDifferencePath) -> CheckedDifferencePlan {
    CheckedDifferencePlan {
        fetch_plan: decide_difference_slice_fetch_plan(checked_path),
        checked_path,
    }
}

/// 按 difference fetch plan 执行切片拉取并转换为统一输入。
pub fn materialize_difference_slice_from_fetch_plan<FQ, FP>(
    fetch_plan: DifferenceSliceFetchPlan,
    fetch_qts_slice: FQ,
    fetch_pts_slice: FP,
) -> Option<DifferencePathSlice>
where
    FQ: FnOnce(i64) -> DifferenceSlice,
    FP: FnOnce(i64) -> DifferenceSlice,
{
    match fetch_plan {
        DifferenceSliceFetchPlan::None => None,
        DifferenceSliceFetchPlan::Qts { from_qts } => {
            Some(DifferencePathSlice::Qts(fetch_qts_slice(from_qts)))
        }
        DifferenceSliceFetchPlan::Pts { from_pts } => {
            Some(DifferencePathSlice::Pts(fetch_pts_slice(from_pts)))
        }
    }
}

/// 执行 getDifference checked 计划并构造响应。
pub fn execute_difference_plan<FQ, FP>(
    plan: CheckedDifferencePlan,
    context: DifferenceBuildContext,
    fetch_qts_slice: FQ,
    fetch_pts_slice: FP,
) -> UpdatesDifference
where
    FQ: FnOnce(i64) -> DifferenceSlice,
    FP: FnOnce(i64) -> DifferenceSlice,
{
    let slice = materialize_difference_slice_from_fetch_plan(
        plan.fetch_plan,
        fetch_qts_slice,
        fetch_pts_slice,
    );
    build_difference_for_path(plan.checked_path, context, slice)
}

/// 基于 fetched fields 执行 getDifference checked 计划并构造响应。
pub fn execute_difference_plan_with_fetched_fields<FQ, FP>(
    plan: CheckedDifferencePlan,
    context: DifferenceBuildContext,
    fetch_qts_slice: FQ,
    fetch_pts_slice: FP,
) -> UpdatesDifference
where
    FQ: FnOnce(i64) -> FetchedSliceFields,
    FP: FnOnce(i64) -> FetchedSliceFields,
{
    execute_difference_plan(
        plan,
        context,
        |from_qts| build_difference_slice_from_fetched_fields(fetch_qts_slice(from_qts)),
        |from_pts| build_difference_slice_from_fetched_fields(fetch_pts_slice(from_pts)),
    )
}

/// 在完成请求/边界校验后，执行 getDifference 计划并构造响应。
pub fn execute_difference_plan_checked<FQ, FP>(
    request: &UpdatesGetDifferenceRequest,
    context: DifferenceBuildContext,
    fetch_qts_slice: FQ,
    fetch_pts_slice: FP,
) -> ProtocolResult<UpdatesDifference>
where
    FQ: FnOnce(i64) -> FetchedSliceFields,
    FP: FnOnce(i64) -> FetchedSliceFields,
{
    let plan = decide_difference_plan_checked_with_context(request, context)?;
    Ok(execute_difference_plan_with_fetched_fields(
        plan,
        context,
        fetch_qts_slice,
        fetch_pts_slice,
    ))
}

/// 在完成请求/边界校验后生成 getDifference 执行计划。
pub fn decide_difference_plan_checked(
    request: &UpdatesGetDifferenceRequest,
    current_pts: i64,
    current_qts: i64,
    current_date: i64,
) -> ProtocolResult<CheckedDifferencePlan> {
    let checked_path = decide_get_difference_path_checked_with_context(
        request,
        build_difference_check_context(current_pts, current_qts, current_date),
    )?;
    Ok(build_checked_difference_plan(checked_path))
}

/// 基于 check-context 在完成请求/边界校验后生成 getDifference 执行计划。
pub fn decide_difference_plan_checked_with_check_context(
    request: &UpdatesGetDifferenceRequest,
    context: DifferenceCheckContext,
) -> ProtocolResult<CheckedDifferencePlan> {
    decide_difference_plan_checked(
        request,
        context.current_pts,
        context.current_qts,
        context.current_date,
    )
}

/// 基于 context 在完成请求/边界校验后生成 getDifference 执行计划。
pub fn decide_difference_plan_checked_with_context(
    request: &UpdatesGetDifferenceRequest,
    context: DifferenceBuildContext,
) -> ProtocolResult<CheckedDifferencePlan> {
    let check_context = build_difference_check_context_from_build_context(context);
    decide_difference_plan_checked_with_check_context(request, check_context)
}

/// 基于路径构建 getDifference 响应。
pub fn build_difference_for_path(
    checked_path: CheckedDifferencePath,
    context: DifferenceBuildContext,
    slice: Option<DifferencePathSlice>,
) -> UpdatesDifference {
    match checked_path.path {
        GetDifferencePath::Empty => build_updates_difference_empty(context.date, context.seq),
        GetDifferencePath::QtsSlice => {
            let slice = match slice {
                Some(DifferencePathSlice::Qts(value)) => value,
                None => return build_updates_difference_too_long(context.current_pts),
                Some(DifferencePathSlice::Pts(_)) => {
                    return build_updates_difference_too_long(context.current_pts);
                }
            };
            build_difference_from_qts_slice(
                context.current_pts,
                context.current_qts,
                checked_path.requested_qts,
                checked_path.qts_limit,
                slice.earliest_pts,
                slice.has_gap,
                slice.updates,
                slice.update_counts,
                context.date,
                context.seq,
            )
        }
        GetDifferencePath::PtsSlice { qts_limit_exceeded } => {
            let slice = match slice {
                Some(DifferencePathSlice::Pts(value)) => value,
                None => return build_updates_difference_too_long(context.current_pts),
                Some(DifferencePathSlice::Qts(_)) => {
                    return build_updates_difference_too_long(context.current_pts);
                }
            };
            build_difference_from_pts_slice(
                context.current_pts,
                context.current_qts,
                checked_path.requested_qts,
                checked_path.requested_pts,
                checked_path.pts_limit,
                checked_path.pts_total_limit,
                qts_limit_exceeded,
                slice.earliest_pts,
                slice.has_gap,
                slice.updates,
                slice.update_counts,
                context.date,
                context.seq,
            )
        }
    }
}

/// 基于 QTS 切片构建 getDifference 响应。
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub fn build_difference_from_qts_slice(
    current_pts: i64,
    current_qts: i64,
    requested_qts: i64,
    qts_limit: Option<i32>,
    earliest_qts: Option<i64>,
    has_gap: bool,
    updates: Vec<UkUpdate>,
    update_counts: Vec<i32>,
    date: i64,
    seq: i64,
) -> UpdatesDifference {
    if should_return_too_long_for_qts_slice_with_first_count(
        earliest_qts,
        update_counts.first().copied(),
        has_gap,
        requested_qts,
    ) {
        return build_updates_difference_too_long(current_pts);
    }

    let (other_updates, consumed_qts, has_more) =
        truncate_updates_by_count_limit(updates, update_counts, qts_limit);
    let response_qts = if has_more {
        requested_qts.saturating_add(consumed_qts)
    } else {
        current_qts
    };
    let state = build_updates_state(current_pts, response_qts, date, seq);
    build_updates_difference_with_updates(other_updates, state, has_more)
}

/// 基于 PTS 切片构建 getDifference 响应。
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub fn build_difference_from_pts_slice(
    current_pts: i64,
    current_qts: i64,
    requested_qts: i64,
    requested_pts: i64,
    pts_limit: Option<i32>,
    pts_total_limit: Option<i32>,
    qts_limit_exceeded: bool,
    earliest_pts: Option<i64>,
    has_gap: bool,
    updates: Vec<UkUpdate>,
    update_counts: Vec<i32>,
    date: i64,
    seq: i64,
) -> UpdatesDifference {
    let total_count = total_update_count(updates.len(), update_counts.clone());
    let total_limit_exceeded = pts_total_limit
        .filter(|limit| *limit > 0)
        .map(|limit| total_count > limit as i64)
        .unwrap_or(false);
    if should_return_too_long_for_pts_slice_with_first_count(
        updates.len(),
        earliest_pts,
        update_counts.first().copied(),
        has_gap,
        requested_pts,
        total_limit_exceeded,
        qts_limit_exceeded,
    ) {
        return build_updates_difference_too_long(current_pts);
    }

    let (other_updates, consumed_pts, has_more) =
        truncate_updates_by_count_limit(updates, update_counts, pts_limit);
    let response_pts = if has_more {
        requested_pts.saturating_add(consumed_pts)
    } else {
        current_pts
    };
    let response_qts = if requested_qts < current_qts {
        requested_qts
    } else {
        current_qts
    };
    let state = build_updates_state(response_pts, response_qts, date, seq);
    build_updates_difference_with_updates(other_updates, state, has_more)
}

fn clamp_i64_to_i32(value: i64) -> i32 {
    if value > i32::MAX as i64 {
        i32::MAX
    } else if value < i32::MIN as i64 {
        i32::MIN
    } else {
        value as i32
    }
}

fn build_channel_dialog(app_id: i64, channel_id: i64, pts: i64) -> Dialog {
    let peer = Peer {
        kind: Some(peer::Kind::PeerChannel(PeerChannelCtor {
            channel_id,
            app_id: Some(app_id),
        })),
    };
    let notify_settings = PeerNotifySettings {
        kind: Some(peer_notify_settings::Kind::PeerNotifySettings(
            PeerNotifySettingsCtor {
                show_previews: None,
                silent: None,
                mute_until: None,
                ios_sound: None,
                android_sound: None,
                other_sound: None,
                stories_muted: None,
                stories_hide_sender: None,
                stories_ios_sound: None,
                stories_android_sound: None,
                stories_other_sound: None,
            },
        )),
    };

    Dialog {
        kind: Some(dialog::Kind::Dialog(DialogCtor {
            app_id: Some(app_id),
            pinned: None,
            unread_mark: None,
            view_forum_as_messages: None,
            peer: Some(peer),
            top_message: 0,
            read_inbox_max_id: 0,
            read_outbox_max_id: 0,
            unread_count: 0,
            unread_mentions_count: 0,
            unread_reactions_count: 0,
            notify_settings: Some(notify_settings),
            pts: Some(clamp_i64_to_i32(pts)),
            draft: None,
            folder_id: None,
            ttl_period: None,
        })),
    }
}

/// getState 计算器（预留）。
#[derive(Debug, Default, Clone, Copy)]
pub struct GetStateComputer;

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_rpc_error(result: ProtocolResult<()>, code: i32, message: &str) {
        match result {
            Err(ProtocolError::RpcError {
                code: actual_code,
                message: actual_message,
            }) => {
                assert_eq!(actual_code, code);
                assert_eq!(actual_message, message);
            }
            other => panic!("unexpected result: {:?}", other),
        }
    }

    #[test]
    fn validate_get_difference_request_rejects_negative_timestamps() {
        let request = UpdatesGetDifferenceRequest {
            pts: -1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        assert_rpc_error(
            validate_get_difference_request(&request),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn validate_get_difference_request_rejects_negative_limits() {
        let request = UpdatesGetDifferenceRequest {
            pts: 0,
            pts_limit: Some(-1),
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        assert_rpc_error(
            validate_get_difference_request(&request),
            400,
            "LIMIT_INVALID",
        );
    }

    #[test]
    fn validate_get_difference_bounds_rejects_ahead_of_server_state() {
        let request = UpdatesGetDifferenceRequest {
            pts: 2,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        assert_rpc_error(
            validate_get_difference_bounds(&request, 1, 1, 0),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn validate_get_channel_difference_bounds_rejects_ahead_of_server_state() {
        assert_rpc_error(
            validate_get_channel_difference_bounds(2, 1),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn validate_get_channel_difference_bounds_accepts_equal_or_behind_state() {
        assert!(validate_get_channel_difference_bounds(1, 1).is_ok());
        assert!(validate_get_channel_difference_bounds(0, 1).is_ok());
    }

    #[test]
    fn is_qts_limit_exceeded_respects_limit_and_direction() {
        assert!(!is_qts_limit_exceeded(10, 10, Some(1)));
        assert!(!is_qts_limit_exceeded(10, 8, Some(3)));
        assert!(is_qts_limit_exceeded(10, 8, Some(1)));
        assert!(!is_qts_limit_exceeded(10, 8, None));
    }

    #[test]
    fn positive_limit_or_unbounded_converts_non_positive_to_max() {
        assert_eq!(positive_limit_or_unbounded(None), usize::MAX);
        assert_eq!(positive_limit_or_unbounded(Some(0)), usize::MAX);
        assert_eq!(positive_limit_or_unbounded(Some(-1)), usize::MAX);
        assert_eq!(positive_limit_or_unbounded(Some(7)), 7usize);
    }

    #[test]
    fn normalize_channel_difference_limit_defaults_to_100() {
        assert_eq!(normalize_channel_difference_limit(0), 100usize);
        assert_eq!(normalize_channel_difference_limit(-1), 100usize);
        assert_eq!(normalize_channel_difference_limit(3), 3usize);
    }

    #[test]
    fn should_return_too_long_for_qts_slice_matches_gap_and_earliest_rules() {
        assert!(!should_return_too_long_for_qts_slice(Some(9), false, 8));
        assert!(should_return_too_long_for_qts_slice(Some(10), false, 8));
        assert!(should_return_too_long_for_qts_slice(Some(9), true, 8));
        assert!(!should_return_too_long_for_qts_slice(None, false, 8));
    }

    #[test]
    fn should_return_too_long_for_pts_slice_respects_all_triggers() {
        assert!(should_return_too_long_for_pts_slice(
            0,
            Some(9),
            false,
            8,
            false,
            false
        ));
        assert!(should_return_too_long_for_pts_slice(
            1,
            Some(11),
            false,
            8,
            false,
            false
        ));
        assert!(should_return_too_long_for_pts_slice(
            1,
            Some(9),
            true,
            8,
            false,
            false
        ));
        assert!(should_return_too_long_for_pts_slice(
            1,
            Some(9),
            false,
            8,
            true,
            false
        ));
        assert!(should_return_too_long_for_pts_slice(
            1,
            Some(9),
            false,
            8,
            false,
            true
        ));
        assert!(!should_return_too_long_for_pts_slice(
            1,
            Some(9),
            false,
            8,
            false,
            false
        ));
    }

    #[test]
    fn truncate_updates_by_limit_truncates_and_sets_has_more() {
        let (updates, has_more) = truncate_updates_by_limit(vec![1, 2, 3], Some(2));
        assert_eq!(updates, vec![1, 2]);
        assert!(has_more);

        let (updates, has_more) = truncate_updates_by_limit(vec![1, 2], Some(2));
        assert_eq!(updates, vec![1, 2]);
        assert!(!has_more);

        let (updates, has_more) = truncate_updates_by_limit(vec![1, 2, 3], Some(0));
        assert_eq!(updates, vec![1, 2, 3]);
        assert!(!has_more);
    }

    #[test]
    fn truncate_updates_to_count_limit_truncates_and_sets_has_more() {
        let (updates, has_more) = truncate_updates_to_count_limit(vec![1, 2, 3], 2);
        assert_eq!(updates, vec![1, 2]);
        assert!(has_more);

        let (updates, has_more) = truncate_updates_to_count_limit(vec![1, 2], 2);
        assert_eq!(updates, vec![1, 2]);
        assert!(!has_more);
    }

    #[test]
    fn should_return_too_long_for_channel_slice_respects_gap_and_earliest_rules() {
        assert!(should_return_too_long_for_channel_slice(
            0,
            Some(9),
            false,
            8
        ));
        assert!(should_return_too_long_for_channel_slice(
            1,
            Some(11),
            false,
            8
        ));
        assert!(should_return_too_long_for_channel_slice(
            1,
            Some(9),
            true,
            8
        ));
        assert!(!should_return_too_long_for_channel_slice(
            1,
            Some(9),
            false,
            8
        ));
    }

    #[test]
    fn build_channel_difference_empty_sets_expected_fields() {
        let response = build_channel_difference_empty(12);
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(value)) => {
                assert_eq!(value.r#final, Some(true));
                assert_eq!(value.pts, 12);
                assert_eq!(value.timeout, Some(1));
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_channel_difference_too_long_sets_expected_fields() {
        let response = build_channel_difference_too_long(9, 777, 12);
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(value)) => {
                assert_eq!(value.r#final, Some(true));
                let dialog = value.dialog.expect("missing dialog");
                match dialog.kind {
                    Some(dialog::Kind::Dialog(inner)) => {
                        assert_eq!(inner.pts, Some(12));
                        let peer = inner.peer.expect("missing peer");
                        match peer.kind {
                            Some(peer::Kind::PeerChannel(channel)) => {
                                assert_eq!(channel.channel_id, 777);
                                assert_eq!(channel.app_id, Some(9));
                            }
                            other => panic!("unexpected peer kind: {:?}", other),
                        }
                    }
                    other => panic!("unexpected dialog kind: {:?}", other),
                }
                assert_eq!(value.timeout, Some(1));
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_channel_difference_updates_reflects_has_more_and_pts() {
        let response = build_channel_difference_updates(
            0,
            20,
            vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
            true,
        );
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                assert_eq!(value.r#final, Some(false));
                assert_eq!(value.pts, 2);
                assert_eq!(value.other_updates.len(), 2);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }

        let response = build_channel_difference_updates(
            5,
            20,
            vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
            false,
        );
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                assert_eq!(value.r#final, Some(true));
                assert_eq!(value.pts, 20);
                assert_eq!(value.other_updates.len(), 2);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_channel_difference_from_slice_returns_too_long_when_gap_exists() {
        let response = build_channel_difference_from_slice(
            9,
            777,
            0,
            20,
            10,
            Some(1),
            true,
            vec![UkUpdate { kind: None }],
        );
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(value)) => {
                let dialog = value.dialog.expect("missing dialog");
                match dialog.kind {
                    Some(dialog::Kind::Dialog(inner)) => {
                        assert_eq!(inner.pts, Some(20));
                    }
                    other => panic!("unexpected dialog kind: {:?}", other),
                }
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn channel_difference_too_long_uses_pts_count_boundary() {
        let response = execute_channel_difference_plan_with_fetched_fields(
            CheckedChannelDifferencePlan {
                path: GetChannelDifferencePath::Slice,
                fetch_plan: ChannelDifferenceSliceFetchPlan::Slice { from_pts: 0 },
            },
            ChannelDifferenceBuildContext {
                app_id: 9,
                channel_id: 777,
                requested_pts: 1,
                current_pts: 4,
                limit: 10,
            },
            |_| {
                build_fetched_slice_fields_with_counts(
                    Some(4),
                    false,
                    vec![UkUpdate { kind: None }],
                    vec![3],
                )
            },
        );

        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                assert_eq!(value.pts, 4);
                assert_eq!(value.r#final, Some(true));
                assert_eq!(value.other_updates.len(), 1);
            }
            other => panic!("count-covered first channel update must not be TooLong: {other:?}"),
        }
    }

    #[test]
    fn build_channel_difference_from_slice_respects_default_limit_and_has_more() {
        let updates: Vec<UkUpdate> = (0..101).map(|_| UkUpdate { kind: None }).collect();
        let response =
            build_channel_difference_from_slice(9, 777, 0, 200, 0, Some(1), false, updates);
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                assert_eq!(value.r#final, Some(false));
                assert_eq!(value.pts, 100);
                assert_eq!(value.other_updates.len(), 100);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_channel_difference_from_fetched_fields_uses_pts_count_for_limit_and_intermediate_pts()
    {
        let response = execute_channel_difference_plan_with_fetched_fields(
            CheckedChannelDifferencePlan {
                path: GetChannelDifferencePath::Slice,
                fetch_plan: ChannelDifferenceSliceFetchPlan::Slice { from_pts: 0 },
            },
            ChannelDifferenceBuildContext {
                app_id: 9,
                channel_id: 777,
                requested_pts: 0,
                current_pts: 5,
                limit: 3,
            },
            |_| {
                build_fetched_slice_fields_with_counts(
                    Some(3),
                    false,
                    vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
                    vec![3, 2],
                )
            },
        );

        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                assert_eq!(value.r#final, Some(false));
                assert_eq!(value.pts, 3);
                assert_eq!(value.timeout, None);
                assert_eq!(value.other_updates.len(), 1);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_fetched_slice_fields_sets_expected_fields() {
        let fields = build_fetched_slice_fields(Some(6), true, vec![UkUpdate { kind: None }]);
        assert_eq!(fields.earliest_pts, Some(6));
        assert!(fields.has_gap);
        assert_eq!(fields.updates.len(), 1);
    }

    #[test]
    fn build_channel_difference_slice_from_fetched_fields_sets_expected_fields() {
        let slice = build_channel_difference_slice_from_fetched_fields(build_fetched_slice_fields(
            Some(11),
            false,
            vec![UkUpdate { kind: None }],
        ));
        assert_eq!(slice.earliest_pts, Some(11));
        assert!(!slice.has_gap);
        assert_eq!(slice.updates.len(), 1);
    }

    #[test]
    fn build_channel_difference_slice_sets_expected_fields() {
        let slice = build_channel_difference_slice(Some(7), true, vec![UkUpdate { kind: None }]);
        assert_eq!(slice.earliest_pts, Some(7));
        assert!(slice.has_gap);
        assert_eq!(slice.updates.len(), 1);
    }

    #[test]
    fn build_channel_difference_context_sets_expected_fields() {
        let context = build_channel_difference_context(9, 777, 3, 5, 10);
        assert_eq!(context.app_id, 9);
        assert_eq!(context.channel_id, 777);
        assert_eq!(context.requested_pts, 3);
        assert_eq!(context.current_pts, 5);
        assert_eq!(context.limit, 10);
    }

    #[test]
    fn build_channel_difference_check_context_sets_expected_fields() {
        let context = build_channel_difference_check_context(3, 5);
        assert_eq!(context.requested_pts, 3);
        assert_eq!(context.current_pts, 5);
    }

    #[test]
    fn build_channel_difference_check_context_from_build_context_sets_expected_fields() {
        let context = build_channel_difference_check_context_from_build_context(
            build_channel_difference_context(9, 777, 3, 5, 10),
        );
        assert_eq!(context.requested_pts, 3);
        assert_eq!(context.current_pts, 5);
    }

    #[test]
    fn decide_get_channel_difference_path_routes_empty_and_slice() {
        assert_eq!(
            decide_get_channel_difference_path(10, 10),
            GetChannelDifferencePath::Empty
        );
        assert_eq!(
            decide_get_channel_difference_path(11, 10),
            GetChannelDifferencePath::Empty
        );
        assert_eq!(
            decide_get_channel_difference_path(9, 10),
            GetChannelDifferencePath::Slice
        );
    }

    #[test]
    fn decide_get_channel_difference_path_checked_rejects_ahead_of_server_state() {
        assert_rpc_error(
            decide_get_channel_difference_path_checked(2, 1).map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn decide_get_channel_difference_path_checked_returns_path_when_valid() {
        assert_eq!(
            decide_get_channel_difference_path_checked(1, 1).expect("equal pts should be valid"),
            GetChannelDifferencePath::Empty
        );
        assert_eq!(
            decide_get_channel_difference_path_checked(0, 1).expect("behind pts should be valid"),
            GetChannelDifferencePath::Slice
        );
    }

    #[test]
    fn decide_get_channel_difference_path_checked_with_context_rejects_ahead_of_server_state() {
        assert_rpc_error(
            decide_get_channel_difference_path_checked_with_context(
                build_channel_difference_check_context(6, 5),
            )
            .map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn decide_get_channel_difference_path_checked_with_context_returns_path_when_valid() {
        assert_eq!(
            decide_get_channel_difference_path_checked_with_context(
                build_channel_difference_check_context(5, 5),
            )
            .expect("equal pts should be valid"),
            GetChannelDifferencePath::Empty
        );
        assert_eq!(
            decide_get_channel_difference_path_checked_with_context(
                build_channel_difference_check_context(4, 5),
            )
            .expect("behind pts should be valid"),
            GetChannelDifferencePath::Slice
        );
    }

    #[test]
    fn decide_get_channel_difference_path_checked_matches_context_variant() {
        let direct = decide_get_channel_difference_path_checked(4, 5)
            .expect("direct checked path should succeed");
        let via_context = decide_get_channel_difference_path_checked_with_context(
            build_channel_difference_check_context(4, 5),
        )
        .expect("context checked path should succeed");
        assert_eq!(direct, via_context);
    }

    #[test]
    fn decide_channel_difference_slice_fetch_plan_returns_none_for_empty_path() {
        let plan = decide_channel_difference_slice_fetch_plan(GetChannelDifferencePath::Empty, 10);
        assert_eq!(plan, ChannelDifferenceSliceFetchPlan::None);
    }

    #[test]
    fn decide_channel_difference_slice_fetch_plan_returns_slice_plan_for_slice_path() {
        let plan = decide_channel_difference_slice_fetch_plan(GetChannelDifferencePath::Slice, 7);
        assert_eq!(plan, ChannelDifferenceSliceFetchPlan::Slice { from_pts: 7 });
    }

    #[test]
    fn build_checked_channel_difference_plan_sets_fetch_plan_from_path() {
        let empty = build_checked_channel_difference_plan(GetChannelDifferencePath::Empty, 7);
        assert_eq!(
            empty,
            CheckedChannelDifferencePlan {
                path: GetChannelDifferencePath::Empty,
                fetch_plan: ChannelDifferenceSliceFetchPlan::None,
            }
        );

        let slice = build_checked_channel_difference_plan(GetChannelDifferencePath::Slice, 7);
        assert_eq!(
            slice,
            CheckedChannelDifferencePlan {
                path: GetChannelDifferencePath::Slice,
                fetch_plan: ChannelDifferenceSliceFetchPlan::Slice { from_pts: 7 },
            }
        );
    }

    #[test]
    fn materialize_channel_slice_from_fetch_plan_none_returns_none() {
        let slice = materialize_channel_slice_from_fetch_plan(
            ChannelDifferenceSliceFetchPlan::None,
            |_| panic!("fetch closure should not be called for none plan"),
        );
        assert!(slice.is_none());
    }

    #[test]
    fn materialize_channel_slice_from_fetch_plan_slice_returns_fetched_slice() {
        let slice = materialize_channel_slice_from_fetch_plan(
            ChannelDifferenceSliceFetchPlan::Slice { from_pts: 7 },
            |from_pts| {
                build_channel_difference_slice(Some(from_pts), false, vec![UkUpdate { kind: None }])
            },
        );
        match slice {
            Some(ChannelDifferenceSlice {
                earliest_pts,
                has_gap,
                updates,
                ..
            }) => {
                assert_eq!(earliest_pts, Some(7));
                assert!(!has_gap);
                assert_eq!(updates.len(), 1);
            }
            None => panic!("expected fetched channel slice"),
        }
    }

    #[test]
    fn decide_channel_difference_plan_checked_rejects_ahead_of_server_state() {
        assert_rpc_error(
            decide_channel_difference_plan_checked(2, 1).map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn decide_channel_difference_plan_checked_returns_path_and_plan() {
        let empty =
            decide_channel_difference_plan_checked(5, 5).expect("equal pts should be valid");
        assert_eq!(
            empty,
            CheckedChannelDifferencePlan {
                path: GetChannelDifferencePath::Empty,
                fetch_plan: ChannelDifferenceSliceFetchPlan::None,
            }
        );

        let slice =
            decide_channel_difference_plan_checked(4, 5).expect("behind pts should be valid");
        assert_eq!(
            slice,
            CheckedChannelDifferencePlan {
                path: GetChannelDifferencePath::Slice,
                fetch_plan: ChannelDifferenceSliceFetchPlan::Slice { from_pts: 4 },
            }
        );
    }

    #[test]
    fn decide_channel_difference_plan_checked_with_check_context_rejects_ahead_of_server_state() {
        assert_rpc_error(
            decide_channel_difference_plan_checked_with_check_context(
                build_channel_difference_check_context(6, 5),
            )
            .map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn decide_channel_difference_plan_checked_with_check_context_returns_path_and_plan() {
        let plan = decide_channel_difference_plan_checked_with_check_context(
            build_channel_difference_check_context(3, 5),
        )
        .expect("checked plan should succeed");
        assert_eq!(
            plan,
            CheckedChannelDifferencePlan {
                path: GetChannelDifferencePath::Slice,
                fetch_plan: ChannelDifferenceSliceFetchPlan::Slice { from_pts: 3 },
            }
        );
    }

    #[test]
    fn decide_channel_difference_plan_checked_with_context_rejects_ahead_of_server_state() {
        assert_rpc_error(
            decide_channel_difference_plan_checked_with_context(ChannelDifferenceBuildContext {
                app_id: 9,
                channel_id: 777,
                requested_pts: 6,
                current_pts: 5,
                limit: 10,
            })
            .map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn decide_channel_difference_plan_checked_with_context_returns_path_and_plan() {
        let plan =
            decide_channel_difference_plan_checked_with_context(ChannelDifferenceBuildContext {
                app_id: 9,
                channel_id: 777,
                requested_pts: 3,
                current_pts: 5,
                limit: 10,
            })
            .expect("checked plan should succeed");
        assert_eq!(
            plan,
            CheckedChannelDifferencePlan {
                path: GetChannelDifferencePath::Slice,
                fetch_plan: ChannelDifferenceSliceFetchPlan::Slice { from_pts: 3 },
            }
        );
    }

    #[test]
    fn decide_channel_difference_plan_checked_matches_context_variant() {
        let direct = decide_channel_difference_plan_checked(3, 5)
            .expect("direct checked plan should succeed");
        let via_context =
            decide_channel_difference_plan_checked_with_context(ChannelDifferenceBuildContext {
                app_id: 9,
                channel_id: 777,
                requested_pts: 3,
                current_pts: 5,
                limit: 10,
            })
            .expect("context checked plan should succeed");
        assert_eq!(direct, via_context);
    }

    #[test]
    fn decide_channel_difference_plan_checked_with_check_context_matches_direct_variant() {
        let direct = decide_channel_difference_plan_checked(3, 5)
            .expect("direct checked plan should succeed");
        let via_check_context = decide_channel_difference_plan_checked_with_check_context(
            build_channel_difference_check_context(3, 5),
        )
        .expect("check-context checked plan should succeed");
        assert_eq!(direct, via_check_context);
    }

    #[test]
    fn execute_channel_difference_plan_empty_skips_fetch_and_returns_empty() {
        let response = execute_channel_difference_plan(
            CheckedChannelDifferencePlan {
                path: GetChannelDifferencePath::Empty,
                fetch_plan: ChannelDifferenceSliceFetchPlan::None,
            },
            ChannelDifferenceBuildContext {
                app_id: 9,
                channel_id: 777,
                requested_pts: 9,
                current_pts: 9,
                limit: 10,
            },
            |_| panic!("fetch closure should not be called for empty plan"),
        );
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(value)) => {
                assert_eq!(value.pts, 9);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn execute_channel_difference_plan_slice_fetches_and_builds_difference() {
        let response = execute_channel_difference_plan(
            CheckedChannelDifferencePlan {
                path: GetChannelDifferencePath::Slice,
                fetch_plan: ChannelDifferenceSliceFetchPlan::Slice { from_pts: 3 },
            },
            ChannelDifferenceBuildContext {
                app_id: 9,
                channel_id: 777,
                requested_pts: 3,
                current_pts: 5,
                limit: 10,
            },
            |from_pts| {
                assert_eq!(from_pts, 3);
                build_channel_difference_slice(Some(4), false, vec![UkUpdate { kind: None }])
            },
        );
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                assert_eq!(value.r#final, Some(true));
                assert_eq!(value.pts, 5);
                assert_eq!(value.other_updates.len(), 1);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn execute_channel_difference_plan_with_fetched_fields_fetches_and_builds_difference() {
        let response = execute_channel_difference_plan_with_fetched_fields(
            CheckedChannelDifferencePlan {
                path: GetChannelDifferencePath::Slice,
                fetch_plan: ChannelDifferenceSliceFetchPlan::Slice { from_pts: 3 },
            },
            ChannelDifferenceBuildContext {
                app_id: 9,
                channel_id: 777,
                requested_pts: 3,
                current_pts: 5,
                limit: 10,
            },
            |from_pts| {
                assert_eq!(from_pts, 3);
                build_fetched_slice_fields(Some(4), false, vec![UkUpdate { kind: None }])
            },
        );
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                assert_eq!(value.r#final, Some(true));
                assert_eq!(value.pts, 5);
                assert_eq!(value.other_updates.len(), 1);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn execute_channel_difference_plan_checked_rejects_ahead_of_server_state() {
        assert_rpc_error(
            execute_channel_difference_plan_checked(
                ChannelDifferenceBuildContext {
                    app_id: 9,
                    channel_id: 777,
                    requested_pts: 6,
                    current_pts: 5,
                    limit: 10,
                },
                |_| panic!("fetch closure should not be called for invalid request"),
            )
            .map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn execute_channel_difference_plan_checked_fetches_slice_and_builds_difference() {
        let response = execute_channel_difference_plan_checked(
            ChannelDifferenceBuildContext {
                app_id: 9,
                channel_id: 777,
                requested_pts: 3,
                current_pts: 5,
                limit: 10,
            },
            |from_pts| {
                assert_eq!(from_pts, 3);
                build_fetched_slice_fields(Some(4), false, vec![UkUpdate { kind: None }])
            },
        )
        .expect("checked execution should succeed");
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifference(value)) => {
                assert_eq!(value.r#final, Some(true));
                assert_eq!(value.pts, 5);
                assert_eq!(value.other_updates.len(), 1);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_channel_difference_for_path_empty_ignores_slice() {
        let response = build_channel_difference_for_path(
            GetChannelDifferencePath::Empty,
            ChannelDifferenceBuildContext {
                app_id: 9,
                channel_id: 777,
                requested_pts: 0,
                current_pts: 9,
                limit: 10,
            },
            Some(build_channel_difference_slice(
                Some(1),
                false,
                vec![UkUpdate { kind: None }],
            )),
        );
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceEmpty(value)) => {
                assert_eq!(value.pts, 9);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_channel_difference_for_path_slice_without_slice_data_returns_too_long() {
        let response = build_channel_difference_for_path(
            GetChannelDifferencePath::Slice,
            ChannelDifferenceBuildContext {
                app_id: 9,
                channel_id: 777,
                requested_pts: 0,
                current_pts: 9,
                limit: 10,
            },
            None,
        );
        match response.kind {
            Some(updates_channel_difference::Kind::UpdatesChannelDifferenceTooLong(_)) => {}
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_updates_state_sets_expected_fields() {
        let state = build_updates_state(1, 2, 3, 4);
        match state.kind {
            Some(updates_state::Kind::UpdatesState(value)) => {
                assert_eq!(value.pts, 1);
                assert_eq!(value.qts, 2);
                assert_eq!(value.date, 3);
                assert_eq!(value.seq, 4);
                assert_eq!(value.unread_count, 0);
            }
            other => panic!("unexpected state kind: {:?}", other),
        }
    }

    #[test]
    fn build_updates_difference_empty_and_too_long_set_expected_fields() {
        let empty = build_updates_difference_empty(8, 9);
        match empty.kind {
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(value)) => {
                assert_eq!(value.date, 8);
                assert_eq!(value.seq, 9);
            }
            other => panic!("unexpected empty difference kind: {:?}", other),
        }

        let too_long = build_updates_difference_too_long(7);
        match too_long.kind {
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(value)) => {
                assert_eq!(value.pts, 7);
            }
            other => panic!("unexpected too long difference kind: {:?}", other),
        }
    }

    #[test]
    fn build_updates_difference_with_updates_reflects_has_more() {
        let updates = vec![UkUpdate { kind: None }, UkUpdate { kind: None }];
        let state = build_updates_state(1, 2, 3, 4);
        let slice = build_updates_difference_with_updates(updates.clone(), state.clone(), true);
        match slice.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                assert_eq!(value.other_updates.len(), 2);
                assert!(value.intermediate_state.is_some());
            }
            other => panic!("unexpected slice kind: {:?}", other),
        }

        let full = build_updates_difference_with_updates(updates, state, false);
        match full.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => {
                assert_eq!(value.other_updates.len(), 2);
                assert!(value.state.is_some());
            }
            other => panic!("unexpected full kind: {:?}", other),
        }
    }

    #[test]
    fn should_return_difference_empty_matches_pts_and_qts_rule() {
        assert!(should_return_difference_empty(10, 10, false));
        assert!(should_return_difference_empty(11, 10, false));
        assert!(!should_return_difference_empty(9, 10, false));
        assert!(!should_return_difference_empty(10, 10, true));
    }

    #[test]
    fn decide_get_difference_path_returns_empty_when_pts_synced_and_qts_not_behind() {
        assert_eq!(
            decide_get_difference_path(10, 10, 7, 7, Some(1)),
            GetDifferencePath::Empty
        );
    }

    #[test]
    fn decide_get_difference_path_routes_to_qts_slice_when_only_qts_is_behind() {
        assert_eq!(
            decide_get_difference_path(10, 10, 6, 7, Some(1)),
            GetDifferencePath::QtsSlice
        );
    }

    #[test]
    fn decide_get_difference_path_routes_to_pts_slice_with_qts_limit_state() {
        assert_eq!(
            decide_get_difference_path(8, 10, 6, 7, Some(10)),
            GetDifferencePath::PtsSlice {
                qts_limit_exceeded: false,
            }
        );
        assert_eq!(
            decide_get_difference_path(8, 10, 5, 7, Some(1)),
            GetDifferencePath::PtsSlice {
                qts_limit_exceeded: true,
            }
        );
    }

    #[test]
    fn decide_get_difference_path_checked_rejects_invalid_request() {
        let request = UpdatesGetDifferenceRequest {
            pts: -1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        assert_rpc_error(
            decide_get_difference_path_checked(&request, 0, 0, 0).map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn decide_get_difference_path_checked_returns_decision_and_requested_values() {
        let request = UpdatesGetDifferenceRequest {
            pts: 10,
            pts_limit: None,
            pts_total_limit: None,
            date: 1,
            qts: 6,
            qts_limit: Some(1),
            ..Default::default()
        };
        let checked = decide_get_difference_path_checked(&request, 10, 7, 1)
            .expect("checked path should succeed");
        assert_eq!(checked.requested_pts, 10);
        assert_eq!(checked.requested_qts, 6);
        assert_eq!(checked.path, GetDifferencePath::QtsSlice);
    }

    #[test]
    fn decide_get_difference_path_checked_with_context_rejects_invalid_request() {
        let request = UpdatesGetDifferenceRequest {
            pts: -1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        assert_rpc_error(
            decide_get_difference_path_checked_with_context(
                &request,
                build_difference_check_context(0, 0, 0),
            )
            .map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn decide_get_difference_path_checked_with_context_returns_decision_and_requested_values() {
        let request = UpdatesGetDifferenceRequest {
            pts: 10,
            pts_limit: None,
            pts_total_limit: None,
            date: 1,
            qts: 6,
            qts_limit: Some(1),
            ..Default::default()
        };
        let checked = decide_get_difference_path_checked_with_context(
            &request,
            build_difference_check_context(10, 7, 1),
        )
        .expect("checked path should succeed");
        assert_eq!(checked.requested_pts, 10);
        assert_eq!(checked.requested_qts, 6);
        assert_eq!(checked.path, GetDifferencePath::QtsSlice);
    }

    #[test]
    fn decide_get_difference_path_checked_matches_context_variant() {
        let request = UpdatesGetDifferenceRequest {
            pts: 10,
            pts_limit: None,
            pts_total_limit: None,
            date: 1,
            qts: 6,
            qts_limit: Some(1),
            ..Default::default()
        };
        let direct = decide_get_difference_path_checked(&request, 10, 7, 1)
            .expect("direct checked path should succeed");
        let via_context = decide_get_difference_path_checked_with_context(
            &request,
            build_difference_check_context(10, 7, 1),
        )
        .expect("context checked path should succeed");
        assert_eq!(direct, via_context);
    }

    #[test]
    fn build_difference_slice_sets_expected_fields() {
        let slice = build_difference_slice(Some(8), false, vec![UkUpdate { kind: None }]);
        assert_eq!(slice.earliest_pts, Some(8));
        assert!(!slice.has_gap);
        assert_eq!(slice.updates.len(), 1);
    }

    #[test]
    fn build_difference_slice_from_fetched_fields_sets_expected_fields() {
        let slice = build_difference_slice_from_fetched_fields(build_fetched_slice_fields(
            Some(12),
            true,
            vec![UkUpdate { kind: None }],
        ));
        assert_eq!(slice.earliest_pts, Some(12));
        assert!(slice.has_gap);
        assert_eq!(slice.updates.len(), 1);
    }

    #[test]
    fn build_difference_context_sets_expected_fields() {
        let context = build_difference_context(10, 7, 1, 9);
        assert_eq!(context.current_pts, 10);
        assert_eq!(context.current_qts, 7);
        assert_eq!(context.date, 1);
        assert_eq!(context.seq, 9);
    }

    #[test]
    fn build_difference_check_context_sets_expected_fields() {
        let context = build_difference_check_context(10, 7, 1);
        assert_eq!(context.current_pts, 10);
        assert_eq!(context.current_qts, 7);
        assert_eq!(context.current_date, 1);
    }

    #[test]
    fn build_difference_check_context_from_build_context_sets_expected_fields() {
        let context = build_difference_check_context_from_build_context(DifferenceBuildContext {
            current_pts: 10,
            current_qts: 7,
            date: 1,
            seq: 9,
        });
        assert_eq!(context.current_pts, 10);
        assert_eq!(context.current_qts, 7);
        assert_eq!(context.current_date, 1);
    }

    #[test]
    fn decide_difference_slice_fetch_plan_returns_none_for_empty_path() {
        let plan = decide_difference_slice_fetch_plan(CheckedDifferencePath {
            requested_pts: 10,
            requested_qts: 10,
            qts_limit: None,
            pts_limit: None,
            pts_total_limit: None,
            path: GetDifferencePath::Empty,
        });
        assert_eq!(plan, DifferenceSliceFetchPlan::None);
    }

    #[test]
    fn decide_difference_slice_fetch_plan_returns_qts_plan_for_qts_path() {
        let plan = decide_difference_slice_fetch_plan(CheckedDifferencePath {
            requested_pts: 10,
            requested_qts: 6,
            qts_limit: None,
            pts_limit: None,
            pts_total_limit: None,
            path: GetDifferencePath::QtsSlice,
        });
        assert_eq!(plan, DifferenceSliceFetchPlan::Qts { from_qts: 6 });
    }

    #[test]
    fn decide_difference_slice_fetch_plan_returns_pts_plan_for_pts_path() {
        let plan = decide_difference_slice_fetch_plan(CheckedDifferencePath {
            requested_pts: 5,
            requested_qts: 7,
            qts_limit: None,
            pts_limit: None,
            pts_total_limit: None,
            path: GetDifferencePath::PtsSlice {
                qts_limit_exceeded: false,
            },
        });
        assert_eq!(plan, DifferenceSliceFetchPlan::Pts { from_pts: 5 });
    }

    #[test]
    fn build_checked_difference_plan_sets_fetch_plan_from_checked_path() {
        let checked_path = CheckedDifferencePath {
            requested_pts: 5,
            requested_qts: 7,
            qts_limit: None,
            pts_limit: None,
            pts_total_limit: None,
            path: GetDifferencePath::PtsSlice {
                qts_limit_exceeded: false,
            },
        };
        let plan = build_checked_difference_plan(checked_path);
        assert_eq!(
            plan,
            CheckedDifferencePlan {
                checked_path,
                fetch_plan: DifferenceSliceFetchPlan::Pts { from_pts: 5 },
            }
        );
    }

    #[test]
    fn materialize_difference_slice_from_fetch_plan_none_returns_none() {
        let slice = materialize_difference_slice_from_fetch_plan(
            DifferenceSliceFetchPlan::None,
            |_| panic!("qts closure should not be called for none plan"),
            |_| panic!("pts closure should not be called for none plan"),
        );
        assert!(slice.is_none());
    }

    #[test]
    fn materialize_difference_slice_from_fetch_plan_qts_returns_qts_variant() {
        let slice = materialize_difference_slice_from_fetch_plan(
            DifferenceSliceFetchPlan::Qts { from_qts: 6 },
            |from_qts| build_difference_slice(Some(from_qts), false, vec![UkUpdate { kind: None }]),
            |_| panic!("pts closure should not be called for qts plan"),
        );
        match slice {
            Some(DifferencePathSlice::Qts(value)) => {
                assert_eq!(value.earliest_pts, Some(6));
                assert!(!value.has_gap);
                assert_eq!(value.updates.len(), 1);
            }
            other => panic!("unexpected slice variant: {:?}", other),
        }
    }

    #[test]
    fn materialize_difference_slice_from_fetch_plan_pts_returns_pts_variant() {
        let slice = materialize_difference_slice_from_fetch_plan(
            DifferenceSliceFetchPlan::Pts { from_pts: 5 },
            |_| panic!("qts closure should not be called for pts plan"),
            |from_pts| build_difference_slice(Some(from_pts), false, vec![UkUpdate { kind: None }]),
        );
        match slice {
            Some(DifferencePathSlice::Pts(value)) => {
                assert_eq!(value.earliest_pts, Some(5));
                assert!(!value.has_gap);
                assert_eq!(value.updates.len(), 1);
            }
            other => panic!("unexpected slice variant: {:?}", other),
        }
    }

    #[test]
    fn decide_difference_plan_checked_rejects_invalid_request() {
        let request = UpdatesGetDifferenceRequest {
            pts: -1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        assert_rpc_error(
            decide_difference_plan_checked(&request, 0, 0, 0).map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn decide_difference_plan_checked_returns_checked_path_and_plan() {
        let request = UpdatesGetDifferenceRequest {
            pts: 10,
            pts_limit: None,
            pts_total_limit: None,
            date: 1,
            qts: 6,
            qts_limit: Some(1),
            ..Default::default()
        };
        let plan = decide_difference_plan_checked(&request, 10, 7, 1)
            .expect("checked plan should succeed");
        assert_eq!(
            plan,
            CheckedDifferencePlan {
                checked_path: CheckedDifferencePath {
                    requested_pts: 10,
                    requested_qts: 6,
                    qts_limit: Some(1),
                    pts_limit: None,
                    pts_total_limit: None,
                    path: GetDifferencePath::QtsSlice,
                },
                fetch_plan: DifferenceSliceFetchPlan::Qts { from_qts: 6 },
            }
        );
    }

    #[test]
    fn decide_difference_plan_checked_with_check_context_rejects_invalid_request() {
        let request = UpdatesGetDifferenceRequest {
            pts: -1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        assert_rpc_error(
            decide_difference_plan_checked_with_check_context(
                &request,
                build_difference_check_context(0, 0, 0),
            )
            .map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn decide_difference_plan_checked_with_check_context_returns_checked_path_and_plan() {
        let request = UpdatesGetDifferenceRequest {
            pts: 10,
            pts_limit: None,
            pts_total_limit: None,
            date: 1,
            qts: 6,
            qts_limit: Some(1),
            ..Default::default()
        };
        let plan = decide_difference_plan_checked_with_check_context(
            &request,
            build_difference_check_context(10, 7, 1),
        )
        .expect("checked plan should succeed");
        assert_eq!(
            plan,
            CheckedDifferencePlan {
                checked_path: CheckedDifferencePath {
                    requested_pts: 10,
                    requested_qts: 6,
                    qts_limit: Some(1),
                    pts_limit: None,
                    pts_total_limit: None,
                    path: GetDifferencePath::QtsSlice,
                },
                fetch_plan: DifferenceSliceFetchPlan::Qts { from_qts: 6 },
            }
        );
    }

    #[test]
    fn decide_difference_plan_checked_with_context_rejects_invalid_request() {
        let request = UpdatesGetDifferenceRequest {
            pts: -1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        assert_rpc_error(
            decide_difference_plan_checked_with_context(
                &request,
                DifferenceBuildContext {
                    current_pts: 0,
                    current_qts: 0,
                    date: 0,
                    seq: 0,
                },
            )
            .map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn decide_difference_plan_checked_with_context_returns_checked_path_and_plan() {
        let request = UpdatesGetDifferenceRequest {
            pts: 10,
            pts_limit: None,
            pts_total_limit: None,
            date: 1,
            qts: 6,
            qts_limit: Some(1),
            ..Default::default()
        };
        let plan = decide_difference_plan_checked_with_context(
            &request,
            DifferenceBuildContext {
                current_pts: 10,
                current_qts: 7,
                date: 1,
                seq: 0,
            },
        )
        .expect("checked plan should succeed");
        assert_eq!(
            plan,
            CheckedDifferencePlan {
                checked_path: CheckedDifferencePath {
                    requested_pts: 10,
                    requested_qts: 6,
                    qts_limit: Some(1),
                    pts_limit: None,
                    pts_total_limit: None,
                    path: GetDifferencePath::QtsSlice,
                },
                fetch_plan: DifferenceSliceFetchPlan::Qts { from_qts: 6 },
            }
        );
    }

    #[test]
    fn decide_difference_plan_checked_matches_context_variant() {
        let request = UpdatesGetDifferenceRequest {
            pts: 10,
            pts_limit: None,
            pts_total_limit: None,
            date: 1,
            qts: 6,
            qts_limit: Some(1),
            ..Default::default()
        };
        let direct = decide_difference_plan_checked(&request, 10, 7, 1)
            .expect("direct checked plan should succeed");
        let via_context = decide_difference_plan_checked_with_context(
            &request,
            DifferenceBuildContext {
                current_pts: 10,
                current_qts: 7,
                date: 1,
                seq: 0,
            },
        )
        .expect("context checked plan should succeed");
        assert_eq!(direct, via_context);
    }

    #[test]
    fn decide_difference_plan_checked_with_check_context_matches_direct_variant() {
        let request = UpdatesGetDifferenceRequest {
            pts: 10,
            pts_limit: None,
            pts_total_limit: None,
            date: 1,
            qts: 6,
            qts_limit: Some(1),
            ..Default::default()
        };
        let direct = decide_difference_plan_checked(&request, 10, 7, 1)
            .expect("direct checked plan should succeed");
        let via_check_context = decide_difference_plan_checked_with_check_context(
            &request,
            build_difference_check_context(10, 7, 1),
        )
        .expect("check-context checked plan should succeed");
        assert_eq!(direct, via_check_context);
    }

    #[test]
    fn execute_difference_plan_empty_skips_fetch_and_returns_empty() {
        let response = execute_difference_plan(
            CheckedDifferencePlan {
                checked_path: CheckedDifferencePath {
                    requested_pts: 10,
                    requested_qts: 10,
                    qts_limit: None,
                    pts_limit: None,
                    pts_total_limit: None,
                    path: GetDifferencePath::Empty,
                },
                fetch_plan: DifferenceSliceFetchPlan::None,
            },
            DifferenceBuildContext {
                current_pts: 10,
                current_qts: 10,
                date: 7,
                seq: 9,
            },
            |_| panic!("qts closure should not be called for empty plan"),
            |_| panic!("pts closure should not be called for empty plan"),
        );
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(value)) => {
                assert_eq!(value.date, 7);
                assert_eq!(value.seq, 9);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn execute_difference_plan_qts_fetches_and_builds_difference() {
        let response = execute_difference_plan(
            CheckedDifferencePlan {
                checked_path: CheckedDifferencePath {
                    requested_pts: 10,
                    requested_qts: 5,
                    qts_limit: None,
                    pts_limit: None,
                    pts_total_limit: None,
                    path: GetDifferencePath::QtsSlice,
                },
                fetch_plan: DifferenceSliceFetchPlan::Qts { from_qts: 5 },
            },
            DifferenceBuildContext {
                current_pts: 10,
                current_qts: 6,
                date: 7,
                seq: 9,
            },
            |from_qts| {
                assert_eq!(from_qts, 5);
                build_difference_slice(Some(6), false, vec![UkUpdate { kind: None }])
            },
            |_| panic!("pts closure should not be called for qts plan"),
        );
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => {
                assert_eq!(value.other_updates.len(), 1);
                let state = value.state.expect("difference should carry state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.pts, 10);
                        assert_eq!(inner.qts, 6);
                        assert_eq!(inner.date, 7);
                        assert_eq!(inner.seq, 9);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn execute_difference_plan_with_fetched_fields_fetches_qts_and_builds_difference() {
        let response = execute_difference_plan_with_fetched_fields(
            CheckedDifferencePlan {
                checked_path: CheckedDifferencePath {
                    requested_pts: 10,
                    requested_qts: 5,
                    qts_limit: None,
                    pts_limit: None,
                    pts_total_limit: None,
                    path: GetDifferencePath::QtsSlice,
                },
                fetch_plan: DifferenceSliceFetchPlan::Qts { from_qts: 5 },
            },
            DifferenceBuildContext {
                current_pts: 10,
                current_qts: 6,
                date: 7,
                seq: 9,
            },
            |from_qts| {
                assert_eq!(from_qts, 5);
                build_fetched_slice_fields(Some(6), false, vec![UkUpdate { kind: None }])
            },
            |_| panic!("pts closure should not be called for qts plan"),
        );
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => {
                assert_eq!(value.other_updates.len(), 1);
                let state = value.state.expect("difference should carry state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.pts, 10);
                        assert_eq!(inner.qts, 6);
                        assert_eq!(inner.date, 7);
                        assert_eq!(inner.seq, 9);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn execute_difference_plan_checked_rejects_invalid_request() {
        let request = UpdatesGetDifferenceRequest {
            pts: -1,
            pts_limit: None,
            pts_total_limit: None,
            date: 0,
            qts: 0,
            qts_limit: None,
            ..Default::default()
        };
        assert_rpc_error(
            execute_difference_plan_checked(
                &request,
                DifferenceBuildContext {
                    current_pts: 0,
                    current_qts: 0,
                    date: 0,
                    seq: 0,
                },
                |_| panic!("qts closure should not be called for invalid request"),
                |_| panic!("pts closure should not be called for invalid request"),
            )
            .map(|_| ()),
            400,
            "PERSISTENT_TIMESTAMP_INVALID",
        );
    }

    #[test]
    fn execute_difference_plan_checked_fetches_qts_and_builds_difference() {
        let request = UpdatesGetDifferenceRequest {
            pts: 10,
            pts_limit: None,
            pts_total_limit: None,
            date: 1,
            qts: 5,
            qts_limit: Some(10),
            ..Default::default()
        };
        let response = execute_difference_plan_checked(
            &request,
            DifferenceBuildContext {
                current_pts: 10,
                current_qts: 6,
                date: 7,
                seq: 9,
            },
            |from_qts| {
                assert_eq!(from_qts, 5);
                build_fetched_slice_fields(Some(6), false, vec![UkUpdate { kind: None }])
            },
            |_| panic!("pts closure should not be called for qts path"),
        )
        .expect("checked execution should succeed");
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => {
                assert_eq!(value.other_updates.len(), 1);
                let state = value.state.expect("difference should carry state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.pts, 10);
                        assert_eq!(inner.qts, 6);
                        assert_eq!(inner.date, 7);
                        assert_eq!(inner.seq, 9);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_difference_for_path_empty_ignores_slice_inputs() {
        let response = build_difference_for_path(
            CheckedDifferencePath {
                requested_pts: 10,
                requested_qts: 10,
                qts_limit: None,
                pts_limit: None,
                pts_total_limit: None,
                path: GetDifferencePath::Empty,
            },
            DifferenceBuildContext {
                current_pts: 10,
                current_qts: 10,
                date: 7,
                seq: 9,
            },
            Some(DifferencePathSlice::Qts(build_difference_slice(
                Some(1),
                false,
                vec![UkUpdate { kind: None }],
            ))),
        );
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifferenceEmpty(value)) => {
                assert_eq!(value.date, 7);
                assert_eq!(value.seq, 9);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_difference_for_path_missing_qts_slice_returns_too_long() {
        let response = build_difference_for_path(
            CheckedDifferencePath {
                requested_pts: 10,
                requested_qts: 9,
                qts_limit: None,
                pts_limit: None,
                pts_total_limit: None,
                path: GetDifferencePath::QtsSlice,
            },
            DifferenceBuildContext {
                current_pts: 10,
                current_qts: 10,
                date: 7,
                seq: 9,
            },
            None,
        );
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(value)) => {
                assert_eq!(value.pts, 10);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_difference_for_path_missing_pts_slice_returns_too_long() {
        let response = build_difference_for_path(
            CheckedDifferencePath {
                requested_pts: 5,
                requested_qts: 5,
                qts_limit: None,
                pts_limit: None,
                pts_total_limit: None,
                path: GetDifferencePath::PtsSlice {
                    qts_limit_exceeded: false,
                },
            },
            DifferenceBuildContext {
                current_pts: 10,
                current_qts: 10,
                date: 7,
                seq: 9,
            },
            None,
        );
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(value)) => {
                assert_eq!(value.pts, 10);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_difference_for_path_mismatched_slice_kind_for_qts_returns_too_long() {
        let response = build_difference_for_path(
            CheckedDifferencePath {
                requested_pts: 10,
                requested_qts: 9,
                qts_limit: None,
                pts_limit: None,
                pts_total_limit: None,
                path: GetDifferencePath::QtsSlice,
            },
            DifferenceBuildContext {
                current_pts: 10,
                current_qts: 10,
                date: 7,
                seq: 9,
            },
            Some(DifferencePathSlice::Pts(build_difference_slice(
                Some(10),
                false,
                vec![UkUpdate { kind: None }],
            ))),
        );
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(value)) => {
                assert_eq!(value.pts, 10);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_difference_for_path_mismatched_slice_kind_for_pts_returns_too_long() {
        let response = build_difference_for_path(
            CheckedDifferencePath {
                requested_pts: 5,
                requested_qts: 5,
                qts_limit: None,
                pts_limit: None,
                pts_total_limit: None,
                path: GetDifferencePath::PtsSlice {
                    qts_limit_exceeded: false,
                },
            },
            DifferenceBuildContext {
                current_pts: 10,
                current_qts: 10,
                date: 7,
                seq: 9,
            },
            Some(DifferencePathSlice::Qts(build_difference_slice(
                Some(5),
                false,
                vec![UkUpdate { kind: None }],
            ))),
        );
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(value)) => {
                assert_eq!(value.pts, 10);
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_difference_from_qts_slice_returns_count_limited_slice_when_qts_limit_exceeded() {
        let response = build_difference_from_qts_slice(
            20,
            10,
            0,
            Some(1),
            Some(1),
            false,
            vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
            vec![1, 1],
            1,
            1,
        );
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                assert_eq!(value.other_updates.len(), 1);
                let state = value
                    .intermediate_state
                    .expect("qts-limited slice should carry intermediate state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.pts, 20);
                        assert_eq!(inner.qts, 1);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_difference_from_pts_slice_keeps_requested_qts_when_qts_is_still_behind() {
        let response = build_difference_from_pts_slice(
            11,
            1,
            0,
            0,
            Some(100),
            None,
            false,
            Some(1),
            false,
            vec![UkUpdate { kind: None }],
            vec![1],
            11,
            12,
        );

        match response.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => {
                let state = value.state.expect("missing state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.pts, 11);
                        assert_eq!(
                            inner.qts, 0,
                            "PTS-only difference must not mark unseen QTS updates as synchronized"
                        );
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_difference_from_qts_slice_returns_slice_when_has_more() {
        let response = build_difference_from_qts_slice(
            20,
            6,
            5,
            Some(1),
            Some(6),
            false,
            vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
            vec![1, 1],
            11,
            12,
        );
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(value)) => {
                assert_eq!(value.other_updates.len(), 1);
                let state = value
                    .intermediate_state
                    .expect("missing intermediate state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.pts, 20);
                        assert_eq!(inner.qts, 6);
                        assert_eq!(inner.date, 11);
                        assert_eq!(inner.seq, 12);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }

    #[test]
    fn build_difference_from_pts_slice_returns_full_difference_when_complete() {
        let response = build_difference_from_pts_slice(
            20,
            8,
            8,
            18,
            Some(10),
            None,
            false,
            Some(19),
            false,
            vec![UkUpdate { kind: None }, UkUpdate { kind: None }],
            vec![1, 1],
            11,
            12,
        );
        match response.kind {
            Some(updates_difference::Kind::UpdatesDifference(value)) => {
                assert_eq!(value.other_updates.len(), 2);
                let state = value.state.expect("missing final state");
                match state.kind {
                    Some(updates_state::Kind::UpdatesState(inner)) => {
                        assert_eq!(inner.pts, 20);
                        assert_eq!(inner.qts, 8);
                        assert_eq!(inner.date, 11);
                        assert_eq!(inner.seq, 12);
                    }
                    other => panic!("unexpected state kind: {:?}", other),
                }
            }
            other => panic!("unexpected response kind: {:?}", other),
        }
    }
}
