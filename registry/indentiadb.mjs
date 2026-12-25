import { createHash } from 'node:crypto';

export const sha = (value) => createHash('sha256').update(value).digest('hex');
export const literal = (value) => JSON.stringify(value);
export const vocab = 'https://id.indentia.ai/arsenal/_/v1/';
export const prefix = 'PREFIX a: <' + vocab + '>\n';

export function check(condition, message) {
  if (!condition) throw new Error(message);
}

export function namespace(tenant) {
  check(typeof tenant === 'string' && /^[a-z0-9][a-z0-9-]{0,62}$/.test(tenant), 'Invalid ARSENAL_TENANT');
  return 'https://id.indentia.ai/sources/' + tenant + '/arsenal/';
}

export class IndentiaDB {
  #endpoint;
  #token;
  constructor({ INDENTIADB_URL, INDENTIADB_TOKEN, ARSENAL_TENANT } = process.env) {
    this.tenant = ARSENAL_TENANT;
    this.ns = namespace(this.tenant);
    const url = new URL(INDENTIADB_URL);
    const local = ['127.0.0.1', '[::1]'].includes(url.hostname);
    check(
      !url.username &&
        !url.password &&
        !url.search &&
        !url.hash &&
        (url.protocol === 'https:' || (local && url.protocol === 'http:')),
      'Use an HTTPS origin or loopback',
    );
    check(local || INDENTIADB_TOKEN, 'A tenant-scoped INDENTIADB_TOKEN is required');
    this.#endpoint = url.href.replace(/\/$/, '');
    this.#token = INDENTIADB_TOKEN;
  }

  async #post(path, statement, type) {
    const headers = {
      'Content-Type': type,
      Accept: path === 'sparql' ? 'application/sparql-results+json' : 'application/json',
    };
    if (this.#token) headers.Authorization = 'Bearer ' + this.#token;
    const response = await fetch(this.#endpoint + '/' + path, {
      method: 'POST',
      headers,
      body: prefix + statement,
      signal: AbortSignal.timeout(30000),
      redirect: 'error',
    });
    check(response.ok, 'IndentiaDB ' + path + ' failed, HTTP ' + response.status);
    return response.json();
  }

  async select(query) {
    const body = await this.#post('sparql', query, 'application/sparql-query');
    check(Array.isArray(body.results?.bindings), 'Missing SPARQL results');
    return body.results.bindings.map((row) =>
      Object.fromEntries(Object.entries(row).map(([field, term]) => [field, term.value])),
    );
  }

  async update(statement) {
    const body = await this.#post('update', statement, 'application/sparql-update');
    check(body.success === true, 'IndentiaDB did not confirm the update');
    return body.affected_triples;
  }
}
