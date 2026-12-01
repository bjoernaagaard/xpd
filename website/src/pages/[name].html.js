import { legacyEndpoint } from '../legacy.mjs';

export const { getStaticPaths, GET } = legacyEndpoint(
  (path) => !path.includes('/'),
  (path) => ({ name: path.replace(/\.html$/, '') }),
);
