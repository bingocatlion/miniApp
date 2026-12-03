import { getConsoleApi } from '../request';

/** Loads the authorized menu tree for the current surface. */
export async function fetchGetUserRoutes() {
  const { api, flat } = await getConsoleApi();
  return flat(() => api.auth.menu());
}
