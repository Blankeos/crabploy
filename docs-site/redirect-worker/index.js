// Permanent redirect from the old address (crabploy-docs.*.workers.dev) to the current one.
const TARGET = "https://crabploy.carloantonioct.workers.dev"

export default {
  fetch(request) {
    const url = new URL(request.url)
    return Response.redirect(`${TARGET}${url.pathname}${url.search}`, 301)
  },
}
