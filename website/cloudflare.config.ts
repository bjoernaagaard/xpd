export default {
  worker: {
    name: "xpd-docs",
    compatibilityDate: "2026-12-04",
    domains: ["xpd.dynd.ai"],
    workersDev: false,
    previewUrls: true,
    assets: {
      htmlHandling: "auto-trailing-slash",
      notFoundHandling: "404-page",
    },
  },
};
