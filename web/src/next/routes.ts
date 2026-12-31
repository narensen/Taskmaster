/** Routes owned by the new bot-first shell (`web/src/next`). All others go to the legacy app. */
export function isNextRoute(pathname: string): boolean {
  const path = pathname.replace(/\/+$/, "") || "/";
  return (
    path === "/" ||
    path === "/needs" ||
    path === "/promises" ||
    path === "/history" ||
    path === "/code" ||
    path.startsWith("/code/") ||
    path === "/settings" ||
    path.startsWith("/settings/") ||
    path.startsWith("/bot/")
  );
}

export function pathnameOf(to: string): string {
  try {
    return new URL(to, window.location.origin).pathname;
  } catch {
    return to.split(/[?#]/)[0] || "/";
  }
}

/** True when navigating from `currentPath` to `targetUrl` crosses between the new shell and legacy app. */
export function crossesAppBoundary(currentPath: string, targetUrl: string): boolean {
  return isNextRoute(currentPath) !== isNextRoute(pathnameOf(targetUrl));
}
