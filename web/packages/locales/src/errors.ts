import { SDK_ERROR_MESSAGES } from './generated-sdk-errors';
import type { ERROR_MESSAGE_KEYS } from './generated-keys';
import { languageIndex } from './languages';
import type { WebLocale } from './languages';

type Translation = readonly [zh: string, en: string, ja: string];

const errors = {
  ...SDK_ERROR_MESSAGES,
  'error.general': ['操作未能完成。请稍后重试。', 'The operation could not be completed. Try again later.', '操作を完了できませんでした。時間を置いて再試行してください。'],
  'error.params.invalid': ['请检查输入参数。', 'Check the submitted values.', '入力内容を確認してください。'],
  'error.resource.not_found': ['找不到此资源。', 'Resource not found.', 'リソースが見つかりません。'],
  'error.service.unavailable': ['服务暂不可用。请稍后重试。', 'The service is temporarily unavailable. Try again later.', 'サービスを一時的に利用できません。時間を置いて再試行してください。'],
  'error.cursor.expired': ['分页位置已过期，请从第一页刷新。', 'This page position has expired. Reload from the first page.', 'ページの位置情報が期限切れです。最初のページから読み直してください。'],
  'error.rate_limited': ['请求过于频繁，请稍后重试。', 'Too many requests. Try again later.', 'リクエストが多すぎます。時間を置いて再試行してください。'],
  'error.sdk.too_old': ['客户端版本过旧，请更新后重试。', 'Update your client and try again.', 'クライアントを更新してから再試行してください。'],
  'error.auth.failed': ['登录失败，请检查用户名和密码。', 'Sign-in failed. Check your username and password.', 'ログインできませんでした。ユーザー名とパスワードを確認してください。'],
  'error.auth.token_expired': ['会话已过期，请重新登录。', 'Your session has expired. Sign in again.', 'セッションの有効期限が切れました。再度ログインしてください。'],
  'error.auth.token_invalid': ['会话已失效，请重新登录。', 'Your session is invalid. Sign in again.', 'セッションが無効です。再度ログインしてください。'],
  'error.permission.denied': ['当前账号没有执行此操作的权限。', 'Your account does not have permission for this action.', 'この操作を行う権限がありません。'],
  'error.auth.mfa_required': ['此操作需要完成两步验证。', 'Complete two-step verification to continue.', '続行するには 2 段階認証が必要です。'],
  'error.auth.csrf': ['请求校验未通过，请刷新页面后重试。', 'Request verification failed. Reload the page and try again.', 'リクエストの確認に失敗しました。ページを読み直して再試行してください。'],
  'error.user.disabled': ['当前账号已停用。', 'This account has been disabled.', 'このアカウントは無効化されています。'],
  'error.user.exists': ['该账号已存在。', 'This account already exists.', 'このアカウントはすでに存在します。'],
  'error.password.mismatch': ['两次输入的密码不一致。', 'The passwords do not match.', '入力されたパスワードが一致しません。'],
  'error.password.wrong': ['密码不正确。', 'The password is incorrect.', 'パスワードが正しくありません。'],
  'error.user.device_limit': ['已达到允许登录的设备数量上限。', 'You have reached the device limit for this account.', 'このアカウントで利用できるデバイス数の上限に達しました。'],
  'error.tenant.not_found': ['找不到此租户。', 'Tenant not found.', 'テナントが見つかりません。'],
  'error.tenant.suspended': ['当前租户已暂停服务。', 'This tenant has been suspended.', 'このテナントは利用停止中です。'],
  'error.tenant.access_denied': ['当前账号无权访问此租户。', 'Your account cannot access this tenant.', 'このテナントにアクセスする権限がありません。'],
  'error.tenant.inactive': ['当前租户尚未启用。', 'This tenant is inactive.', 'このテナントは有効になっていません。'],
  'error.tenant.quota_exceeded': ['超出当前租户的配额。', 'This tenant has exceeded its quota.', 'テナントの利用上限を超えました。'],
  'error.menu.not_found': ['找不到此菜单。', 'Menu not found.', 'メニューが見つかりません。'],
  'error.file.not_found': ['找不到此文件。', 'File not found.', 'ファイルが見つかりません。'],
  'error.file.too_large': ['文件超过允许大小。', 'The file exceeds the size limit.', 'ファイルサイズが上限を超えています。'],
  'error.file.type': ['不支持此文件类型。', 'This file type is not allowed.', 'このファイル形式は使用できません。'],
  'error.file.incomplete': ['文件上传尚未完成。', 'The file upload is incomplete.', 'ファイルのアップロードが完了していません。'],
  'error.miniapp.not_found': ['找不到此小程序。', 'Mini app not found.', 'ミニアプリが見つかりません。'],
  'error.miniapp.suspended': ['此小程序已暂停服务。', 'This mini app has been suspended.', 'このミニアプリは利用停止中です。'],
  'error.miniapp.name_taken': ['该小程序名称已被使用。', 'This mini app name is already in use.', 'このミニアプリ名はすでに使用されています。'],
  'error.miniapp.host_not_bound': ['此小程序尚未绑定到当前宿主。', 'This mini app is not bound to the current host.', 'このミニアプリは現在のホストに紐付いていません。'],
  'error.miniapp.capability': ['此小程序未声明所需能力。', 'This mini app has not declared the required capability.', 'このミニアプリは必要な機能を宣言していません。'],
  'error.package.invalid': ['上传的软件包无效。', 'The uploaded package is invalid.', 'アップロードされたパッケージは無効です。'],
  'error.package.too_large': ['软件包超过允许大小。', 'The package exceeds the size limit.', 'パッケージサイズが上限を超えています。'],
  'error.package.appid_mismatch': ['软件包中的应用 ID 与当前小程序不一致。', 'The package app ID does not match this mini app.', 'パッケージのアプリ ID がこのミニアプリと一致しません。'],
  'error.version.state': ['当前版本状态不允许执行此操作。', 'This operation is unavailable in the current version state.', '現在のバージョン状態ではこの操作を実行できません。'],
  'error.version.not_found': ['找不到此版本。', 'Version not found.', 'バージョンが見つかりません。'],
  'error.package.scan_failed': ['软件包扫描未通过，请查看扫描结果。', 'Package scanning failed. Check the scan results.', 'パッケージのスキャンに失敗しました。スキャン結果を確認してください。'],
  'error.review.required': ['需要先完成审核。', 'Complete the review first.', '先に審査を完了してください。'],
  'error.review.decided': ['此审核已完成裁决。', 'This review has already been decided.', 'この審査はすでに判定されています。'],
  'error.review.reviewer_conflict': ['此审核存在审核人员冲突，需要其他人员处理。', 'A different reviewer must handle this review.', 'この審査は別の担当者が行う必要があります。'],
  'error.review.platform_pending': ['正在等待平台审核。', 'Platform review is pending.', 'プラットフォームの審査待ちです。'],
  'error.review.not_claimed': ['处理前请先领取审核任务。', 'Claim the review before processing it.', '処理を始める前に審査を引き受けてください。'],
  'error.release.gate': ['尚未满足发布条件。', 'The release requirements have not been met.', '公開条件を満たしていません。'],
  'error.release.delisted': ['此小程序已下架。', 'This mini app has been delisted.', 'このミニアプリは公開を停止しています。'],
  'error.release.not_in_rollout': ['当前账号不在本次发布范围内。', 'Your account is outside this rollout.', '現在のアカウントは段階公開の対象外です。'],
  'error.release.ratio': ['灰度发布比例无效。', 'The rollout percentage is invalid.', '段階公開の割合が無効です。'],
  'error.host.key_invalid': ['宿主密钥无效。', 'The host key is invalid.', 'ホストキーが無効です。'],
  'error.host.signature': ['宿主请求签名无效。', 'The host request signature is invalid.', 'ホストリクエストの署名が無効です。'],
  'error.host.code_expired': ['授权码已过期。', 'The authorization code has expired.', '認可コードの有効期限が切れています。'],
  'error.host.suspended': ['此宿主应用已暂停服务。', 'This host app has been suspended.', 'このホストアプリは利用停止中です。'],
  'error.host.manifest_token': ['清单访问令牌无效。', 'The manifest access token is invalid.', 'マニフェストのアクセストークンが無効です。'],
  'error.oauth.invalid_client': ['OAuth 客户端无效。', 'The OAuth client is invalid.', 'OAuth クライアントが無効です。'],
  'error.oauth.invalid_grant': ['OAuth 授权凭据无效或已过期。', 'The OAuth grant is invalid or expired.', 'OAuth の認可情報が無効か期限切れです。'],
  'error.oauth.invalid_scope': ['请求的 OAuth 权限范围无效。', 'The requested OAuth scope is invalid.', '要求された OAuth スコープが無効です。'],
  'error.oauth.consent_required': ['继续前需要用户同意授权。', 'User consent is required to continue.', '続行するにはユーザーの同意が必要です。'],
  'error.oauth.revoked': ['此授权令牌已被吊销。', 'This authorization token has been revoked.', 'この認可トークンは取り消されています。'],
  'error.oauth.refresh_reuse': ['检测到刷新令牌被重复使用，请重新授权。', 'A refresh token was reused. Authorize again.', '更新トークンが再利用されたため、再度認可してください。'],
  'error.oauth.domain': ['此域名未加入 OAuth 允许列表。', 'This domain is not allowed by the OAuth configuration.', 'このドメインは OAuth の設定で許可されていません。'],
  'error.oauth.redirect': ['回调地址与 OAuth 客户端配置不一致。', 'The redirect URL does not match the OAuth client configuration.', 'リダイレクト URL が OAuth クライアントの設定と一致しません。'],
  'error.oauth.client_auth': ['此操作需要 OAuth 客户端认证。', 'This operation requires OAuth client authentication.', 'この操作には OAuth クライアント認証が必要です。'],
  'error.oauth.insufficient_scope': ['当前授权令牌的权限范围不足。', 'The authorization token has insufficient scope.', '認可トークンに必要なスコープがありません。'],
  'error.search.disabled': ['搜索功能未启用。', 'Search is disabled.', '検索機能が無効になっています。'],
  'error.search.unavailable': ['搜索服务暂不可用。', 'Search is temporarily unavailable.', '検索を一時的に利用できません。'],
  'error.analytics.disabled': ['分析功能未启用。', 'Analytics is disabled.', '分析機能が無効になっています。'],
  'error.analytics.unavailable': ['分析服务暂不可用。', 'Analytics is temporarily unavailable.', '分析を一時的に利用できません。'],
  'error.file.quota': ['文件存储空间已达到配额。', 'File storage quota reached.', 'ファイル保存容量の上限に達しました。'],
  'error.file.plan_size': ['文件超过当前套餐允许的大小。', 'The file exceeds the size allowed by your plan.', 'ファイルが現在のプランで許可されたサイズを超えています。'],
  'error.im.disabled': ['即时通信功能未启用。', 'Messaging is disabled.', 'メッセージ機能が無効になっています。'],
  'error.im.session': ['当前账号无权使用此会话。', 'Your account cannot access this conversation.', 'この会話にアクセスする権限がありません。'],
  'error.im.quota': ['已超过即时通信配额。', 'Messaging quota exceeded.', 'メッセージ機能の利用上限を超えました。'],
  'error.request.conflict': ['请求与已有操作冲突。', 'This request conflicts with an existing operation.', 'このリクエストは既存の操作と競合しています。'],
  'error.request.revision': ['数据已被其他人修改，请查看最新版本。', 'Someone else changed this data. Load the latest revision.', '他のユーザーがデータを変更しました。最新版を読み込んでください。'],
  'error.request.second_approval': ['申请已登记，等待另一位审批人处理。', 'The request is awaiting a second approver.', '申請済みです。別の担当者の承認を待っています。'],
} as const satisfies Record<(typeof ERROR_MESSAGE_KEYS)[number], Translation>;

/** Selects local user-facing error strings for the active language. */
export function errorMessages(locale: WebLocale) {
  return Object.fromEntries(Object.entries(errors).map(([key, translations]) => [key, translations[languageIndex[locale]]]));
}

/** Resolves a public error key without exposing diagnostic text from the server. */
export function errorMessage(locale: WebLocale, key: string) {
  const entry = Object.hasOwn(errors, key) ? errors[key as keyof typeof errors] : errors['error.general'];
  return entry[languageIndex[locale]];
}
