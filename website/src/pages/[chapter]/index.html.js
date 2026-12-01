import { legacyEndpoint } from '../../legacy.mjs';

export const { getStaticPaths, GET } = legacyEndpoint(
  (path) => path.endsWith('/index.html'),
  (path) => ({ chapter: path.split('/')[0] }),
);
