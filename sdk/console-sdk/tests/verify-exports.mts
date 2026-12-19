import type { TenantReviewsDecideRequest } from '@mp/console-sdk';
import { initConsoleSdk } from '@mp/console-sdk/tenant';

declare const sdk: Awaited<ReturnType<typeof initConsoleSdk>>;
declare const review: TenantReviewsDecideRequest;
void sdk.management.tenant.reviews.decide('review', review);
// @ts-expect-error A review reference is a string.
void sdk.management.tenant.reviews.decide(1, review);
// @ts-expect-error An operations namespace is unavailable in the tenant package.
void sdk.management.ops;
