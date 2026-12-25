import { request } from "./http";

export type HubRepoType = "model" | "dataset";

export type HubRepo = {
  id: string;
  path: string;
  type: HubRepoType;
  namespace: string;
  name: string;
  visibility: "public" | "internal" | "private";
  owner: string;
  description: string;
  license: string | null;
  task: string | null;
  library: string | null;
  tags: string[];
  gated: { mode?: string } | null;
  mirror: boolean;
  downloads?: number;
  likes?: number;
  created: string;
  updated: string;
};

export type HubRepoList = {
  items: HubRepo[];
  facets: Record<string, Record<string, number>>;
  next_cursor: string | null;
};

export type RepoCreate = {
  type: HubRepoType;
  namespace: string;
  name: string;
  visibility?: string;
  description?: string;
  license?: string | null;
  task?: string | null;
  library?: string | null;
  tags?: string[];
  gated?: { mode?: string } | null;
};

export type RepoPatch = Partial<Omit<RepoCreate, "type" | "namespace" | "name">>;

export type ModelIndex = {
  model: string;
  commit: string;
  created: string;
  tags: string[];
  license: string | null;
  task: string | null;
  library: string | null;
  datasets: string[];
  architecture: string | null;
  dtype: string | null;
  quantization: string | null;
  context_length: number | null;
  chat_template: boolean;
  parameter_count: number | null;
  tensor_count: number | null;
  weights: number;
  formats: string[];
  files: number;
  downloads: number;
  likes: number;
  gated: boolean;
  private: boolean;
  safetensors: { total?: number; parameters?: Record<string, number> } | null;
  gguf: GgufInfo | null;
  card?: string;
};

export type SafetensorsInfo = {
  format: "safetensors";
  tensor_count: number;
  total_parameters: number;
  dtype: string | null;
  dtypes: Record<string, number>;
  header_size: number;
  data_size: number;
  tensors: Record<string, { dtype: string; shape: number[] }>;
};

export type GgufInfo = {
  format: "gguf";
  version: number;
  tensor_count: number;
  metadata_count: number;
  architecture: string | null;
  name: string | null;
  quantization: string | null;
  file_type: number | null;
  context_length: number | null;
  parameter_count: number | null;
  chat_template: boolean;
  metadata: Record<string, unknown>;
  tensors: { name: string; shape: number[]; type: number; offset: number | null }[];
};

export type FileHeader = SafetensorsInfo | GgufInfo;

export type QuantGroup = {
  quant: string;
  total_bytes: number;
  files: { path: string; size: number; sha256: string }[];
};

export type TreeEntry = {
  type: "file" | "directory";
  path: string;
  size?: number;
  oid?: string;
  lfs?: { oid: string; size: number; pointerSize?: number } | null;
};

export type Dependency = {
  repo: string;
  kind: string;
  source: string;
  auto_pull: boolean;
};

export type HubModelInfo = {
  id: string;
  modelId: string;
  author: string;
  sha: string;
  lastModified: string;
  private: boolean;
  gated: boolean | { mode?: string };
  downloads?: number;
  likes?: number;
  tags: string[];
  pipeline_tag?: string | null;
  library_name?: string | null;
  cardData?: { license?: string | null; task_categories?: string | null; datasets?: string[] };
  config?: { model_type?: string | null; architectures?: (string | null)[] };
  siblings: { rfilename: string; size?: number; blobId?: string }[];
  usedStorage?: number;
};

export type HubModelSummary = {
  id: string;
  modelId?: string;
  author?: string;
  sha?: string;
  lastModified?: string;
  private?: boolean;
  gated?: boolean | string;
  downloads?: number;
  likes?: number;
  tags?: string[];
  pipeline_tag?: string | null;
  library_name?: string | null;
  cardData?: { license?: string | null };
};

export type HubDatasetInfo = {
  id: string;
  datasetId: string;
  author: string;
  sha: string;
  lastModified: string;
  private: boolean;
  gated: boolean;
  downloads?: number;
  likes?: number;
  tags: string[];
  cardData?: { license?: string | null; task_categories?: string | null };
  siblings: { rfilename: string; size?: number; blobId?: string }[];
  configs?: unknown;
};

export type DatasetSplit = {
  dataset: string;
  config: string;
  split: string;
  num_rows: number;
  num_bytes: number;
};

export type DatasetFeature = {
  feature_idx: number;
  name: string;
  type: { dtype: string; _type: string };
};

export type DatasetViewerInfo = {
  dataset_info: {
    dataset: string;
    config: string;
    splits: DatasetSplit[];
    features: DatasetFeature[];
    partial: boolean;
  };
};

export type DatasetRows = {
  features: DatasetFeature[];
  rows: { row_idx: number; row: Record<string, unknown>; truncated_cells: number[] }[];
  num_rows_total: number;
  num_rows_per_page: number;
  partial: boolean;
};

export type DatasetStatistics = {
  statistics: {
    column_name: string;
    column_type: string;
    column_statistics: {
      nan_count: number;
      null_count: number;
      min: number | null;
      max: number | null;
      mean: number | null;
      std: number | null;
      num_unique: number;
    };
    column_histogram: unknown;
  }[];
};

export type CollectionItem = {
  id: string;
  uuid: string;
  type: string;
  item_type: string;
  item_id: string;
  note: string;
  position: number;
  created: string;
};

export type Collection = {
  id: string;
  slug: string;
  owner: string;
  title: string;
  description: string;
  private: boolean;
  items: CollectionItem[];
  created: string;
  updated: string;
};

export type Discussion = {
  num: number;
  title: string;
  status: "open" | "closed";
  is_pull_request: boolean;
  author: string;
  created: string;
  updated: string;
  comments: { id: string; author: string; body: string; created: string; hidden?: boolean }[];
  events: { id: string; author: string; body: string; created: string }[];
  merged: boolean;
};

export type AccessRequest = {
  id: string;
  repo: string;
  repo_type: string;
  ns: string;
  name: string;
  user: string;
  state: "pending" | "approved" | "rejected";
  fields: unknown;
  created: string;
  decided_by?: string | null;
  decided_at?: string | null;
};

export type OllamaKey = {
  id: string;
  name: string;
  public_key: string;
  created: string;
};

export type Upstream = {
  id: string;
  name: string;
  kind: string;
  endpoint: string;
  enabled: boolean;
};

export type DiscoverItem = Record<string, unknown> & {
  id?: string;
  modelId?: string;
  author?: string;
  downloads?: number;
  likes?: number;
  lastModified?: string;
  pipeline_tag?: string;
  tags?: string[];
  private?: boolean;
  gated?: boolean | string;
  in_arsenal?: boolean;
  partially_in_arsenal?: boolean;
  arsenal_state?: string;
};

export type DiscoverDetail = DiscoverItem & {
  repo_type?: "model" | "dataset";
  siblings?: { rfilename: string; size?: number }[];
  cardData?: Record<string, unknown>;
  source_url?: string;
};

export type RepoLikeState = { liked: boolean };
export type Likers = { likers: string[]; count: number };

const enc = encodeURIComponent;

export const hub = {
  repos: {
    list: (query: Record<string, string | number | boolean | undefined> = {}) =>
      request<HubRepoList>("/api/hub/repos", { query }),
    create: (body: RepoCreate) => request<HubRepo>("/api/hub/repos", { method: "POST", body }),
    get: (type: HubRepoType, ns: string, name: string) =>
      request<HubRepo>(`/api/hub/repos/${enc(type)}/${enc(ns)}/${enc(name)}`),
    patch: (type: HubRepoType, ns: string, name: string, body: RepoPatch) =>
      request<HubRepo>(`/api/hub/repos/${enc(type)}/${enc(ns)}/${enc(name)}`, { method: "PATCH", body }),
    remove: (type: HubRepoType, ns: string, name: string) =>
      request<void>(`/api/hub/repos/${enc(type)}/${enc(ns)}/${enc(name)}`, { method: "DELETE" }),
  },
  models: {
    list: () => request<HubModelSummary[]>("/api/models"),
    info: (ns: string, name: string) => request<HubModelInfo>(`/api/models/${enc(ns)}/${enc(name)}`),
    revision: (ns: string, name: string, rev: string) =>
      request<HubModelInfo>(`/api/models/${enc(ns)}/${enc(name)}/revision/${enc(rev)}`),
    refs: (ns: string, name: string) =>
      request<{ branches: { name: string; ref: string; targetCommit: string }[]; tags: unknown[]; converts: unknown[] }>(
        `/api/models/${enc(ns)}/${enc(name)}/refs`,
      ),
    tree: (ns: string, name: string, rev: string, recursive = true) =>
      request<TreeEntry[]>(`/api/models/${enc(ns)}/${enc(name)}/tree/${enc(rev)}`, {
        query: { recursive: recursive ? "true" : undefined },
      }),
    file: (ns: string, name: string, rev: string, path: string) =>
      request<string>(`/api/models/${enc(ns)}/${enc(name)}/resolve/${enc(rev)}/${path.split("/").map(enc).join("/")}`, {
        text: true,
      }),
    index: (ns: string, name: string) =>
      request<ModelIndex>(`/api/hub/models/${enc(ns)}/${enc(name)}/index`),
    quants: (ns: string, name: string) =>
      request<{ quants: QuantGroup[] }>(`/api/hub/models/${enc(ns)}/${enc(name)}/quants`),
    header: (ns: string, name: string, path: string) =>
      request<FileHeader>(`/api/hub/models/${enc(ns)}/${enc(name)}/header`, { query: { path } }),
    dependencies: (ns: string, name: string) =>
      request<{ needs: Dependency[]; needed_by: unknown[] }>(`/api/hub/models/${enc(ns)}/${enc(name)}/dependencies`),
    stats: (ns: string, name: string) =>
      request<{ downloads: number; likes: number; by_day: unknown[] }>(`/api/hub/models/${enc(ns)}/${enc(name)}/stats`),
    like: (ns: string, name: string) =>
      request<RepoLikeState>(`/api/models/${enc(ns)}/${enc(name)}/like`, { method: "POST" }),
    unlike: (ns: string, name: string) =>
      request<RepoLikeState>(`/api/models/${enc(ns)}/${enc(name)}/like`, { method: "DELETE" }),
    likers: (ns: string, name: string) => request<Likers>(`/api/models/${enc(ns)}/${enc(name)}/likers`),
  },
  datasets: {
    info: (ns: string, name: string) =>
      request<HubDatasetInfo>(`/api/datasets/${enc(ns)}/${enc(name)}`),
    viewerInfo: (dataset: string, config?: string, split?: string) =>
      request<DatasetViewerInfo>("/datasets-server/info", { query: { dataset, config, split } }),
    splits: (dataset: string, config?: string) =>
      request<{ splits: DatasetSplit[] }>("/datasets-server/splits", { query: { dataset, config } }),
    firstRows: (dataset: string, config?: string, split?: string, length = 100) =>
      request<DatasetRows>("/datasets-server/first-rows", { query: { dataset, config, split, length } }),
    rows: (dataset: string, config: string, split: string, offset: number, length: number) =>
      request<DatasetRows>("/datasets-server/rows", { query: { dataset, config, split, offset, length } }),
    search: (dataset: string, config: string, split: string, query: string, offset: number, length: number) =>
      request<DatasetRows>("/datasets-server/search", { query: { dataset, config, split, query, offset, length } }),
    filter: (
      dataset: string,
      config: string,
      split: string,
      clause: string,
      offset: number,
      length: number,
      orderby?: string,
    ) =>
      request<DatasetRows>("/datasets-server/filter", {
        query: { dataset, config, split, where: clause, orderby, offset, length },
      }),
    statistics: (dataset: string, config?: string, split?: string) =>
      request<DatasetStatistics>("/datasets-server/statistics", { query: { dataset, config, split } }),
    croissant: (ns: string, name: string) =>
      request<Record<string, unknown>>(`/api/datasets/${enc(ns)}/${enc(name)}/croissant`),
    refs: (ns: string, name: string) =>
      request<{ branches: { name: string; ref: string; targetCommit: string }[] }>(
        `/api/datasets/${enc(ns)}/${enc(name)}/refs`,
      ),
    tree: (ns: string, name: string, rev: string, recursive = true) =>
      request<TreeEntry[]>(`/api/datasets/${enc(ns)}/${enc(name)}/tree/${enc(rev)}`, {
        query: { recursive: recursive ? "true" : undefined },
      }),
    file: (ns: string, name: string, rev: string, path: string) =>
      request<string>(`/datasets/${enc(ns)}/${enc(name)}/resolve/${enc(rev)}/${path.split("/").map(enc).join("/")}`, {
        text: true,
      }),
    like: (ns: string, name: string) =>
      request<RepoLikeState>(`/api/datasets/${enc(ns)}/${enc(name)}/like`, { method: "POST" }),
    unlike: (ns: string, name: string) =>
      request<RepoLikeState>(`/api/datasets/${enc(ns)}/${enc(name)}/like`, { method: "DELETE" }),
    likers: (ns: string, name: string) => request<Likers>(`/api/datasets/${enc(ns)}/${enc(name)}/likers`),
  },
  collections: {
    list: (owner?: string) =>
      request<{ items: Collection[]; next_cursor: string | null }>("/api/collections", { query: { owner } }),
    create: (body: { title: string; description?: string; private?: boolean; namespace?: string }) =>
      request<Collection>("/api/collections", { method: "POST", body }),
    get: (owner: string, slug: string) =>
      request<Collection>(`/api/collections/${enc(owner)}/${enc(slug)}`),
    patch: (owner: string, slug: string, body: { title?: string; description?: string; private?: boolean }) =>
      request<Collection>(`/api/collections/${enc(owner)}/${enc(slug)}`, { method: "PATCH", body }),
    remove: (owner: string, slug: string) =>
      request<void>(`/api/collections/${enc(owner)}/${enc(slug)}`, { method: "DELETE" }),
    addItem: (
      owner: string,
      slug: string,
      body: { item_id: string; item_type: string; note?: string; position?: number },
    ) =>
      request<Collection>(`/api/collections/${enc(owner)}/${enc(slug)}/items`, { method: "POST", body }),
    patchItem: (owner: string, slug: string, id: string, body: { note?: string; position?: number }) =>
      request<Collection>(`/api/collections/${enc(owner)}/${enc(slug)}/items/${enc(id)}`, { method: "PATCH", body }),
    removeItem: (owner: string, slug: string, id: string) =>
      request<Collection>(`/api/collections/${enc(owner)}/${enc(slug)}/items/${enc(id)}`, { method: "DELETE" }),
  },
  discussions: {
    list: (type: HubRepoType, ns: string, name: string) =>
      request<{ discussions: Discussion[] }>(`/api/${enc(type)}s/${enc(ns)}/${enc(name)}/discussions`),
    create: (
      type: HubRepoType,
      ns: string,
      name: string,
      body: { title: string; description?: string; body?: string; is_pull_request?: boolean },
    ) => request<Discussion>(`/api/${enc(type)}s/${enc(ns)}/${enc(name)}/discussions`, { method: "POST", body }),
    get: (type: HubRepoType, ns: string, name: string, num: number) =>
      request<Discussion>(`/api/${enc(type)}s/${enc(ns)}/${enc(name)}/discussions/${num}`),
    patch: (
      type: HubRepoType,
      ns: string,
      name: string,
      num: number,
      body: { title?: string; description?: string },
    ) => request<Discussion>(`/api/${enc(type)}s/${enc(ns)}/${enc(name)}/discussions/${num}`, { method: "PATCH", body }),
    comment: (type: HubRepoType, ns: string, name: string, num: number, body: string) =>
      request<Discussion>(`/api/${enc(type)}s/${enc(ns)}/${enc(name)}/discussions/${num}/comment`, {
        method: "POST",
        body: { comment: body },
      }),
    editComment: (type: HubRepoType, ns: string, name: string, num: number, id: string, newContent: string) =>
      request<Discussion>(
        `/api/${enc(type)}s/${enc(ns)}/${enc(name)}/discussions/${num}/comment/${enc(id)}/edit`,
        { method: "POST", body: { new_content: newContent } },
      ),
    hideComment: (type: HubRepoType, ns: string, name: string, num: number, id: string, hidden = true) =>
      request<Discussion>(
        `/api/${enc(type)}s/${enc(ns)}/${enc(name)}/discussions/${num}/comment/${enc(id)}/hide`,
        { method: "POST", body: { hidden } },
      ),
    merge: (type: HubRepoType, ns: string, name: string, num: number) =>
      request<Discussion>(`/api/${enc(type)}s/${enc(ns)}/${enc(name)}/discussions/${num}/merge`, { method: "POST" }),
    status: (type: HubRepoType, ns: string, name: string, num: number, status: "open" | "closed") =>
      request<Discussion>(`/api/${enc(type)}s/${enc(ns)}/${enc(name)}/discussions/${num}/status`, {
        method: "POST",
        body: { status },
      }),
    title: (type: HubRepoType, ns: string, name: string, num: number, title: string) =>
      request<Discussion>(`/api/${enc(type)}s/${enc(ns)}/${enc(name)}/discussions/${num}/title`, {
        method: "POST",
        body: { title },
      }),
  },
  access: {
    listAll: () => request<{ items: AccessRequest[] }>("/api/hub/access-requests"),
    list: (type: HubRepoType, ns: string, name: string) =>
      request<{ items: AccessRequest[] }>(`/api/hub/repos/${enc(type)}/${enc(ns)}/${enc(name)}/access-requests`),
    request: (type: HubRepoType, ns: string, name: string, body: Record<string, unknown> = {}) =>
      request<AccessRequest>(`/api/hub/repos/${enc(type)}/${enc(ns)}/${enc(name)}/access-requests`, {
        method: "POST",
        body,
      }),
    decide: (type: HubRepoType, ns: string, name: string, id: string, state: "approved" | "rejected") =>
      request<AccessRequest>(
        `/api/hub/repos/${enc(type)}/${enc(ns)}/${enc(name)}/access-requests/${enc(id)}`,
        { method: "PATCH", body: { state } },
      ),
  },
  ollamaKeys: {
    list: () => request<{ keys: OllamaKey[] }>("/api/v1/me/ollama-keys"),
    add: (body: { name?: string; public_key: string }) =>
      request<OllamaKey>("/api/v1/me/ollama-keys", { method: "POST", body }),
    remove: (id: string) => request<void>(`/api/v1/me/ollama-keys/${enc(id)}`, { method: "DELETE" }),
  },
  discover: {
    upstreams: () => request<Upstream[]>("/api/hub/upstreams"),
    models: (query: {
      upstream?: string;
      search?: string;
      author?: string;
      filter?: string;
      sort?: string;
      limit?: number;
      cursor?: string;
    }) => request<{ items: DiscoverItem[]; next_cursor: string | null }>("/api/hub/discover/models", { query }),
    model: (ns: string, name: string, upstream?: string) =>
      request<DiscoverDetail>(`/api/hub/discover/models/${enc(ns)}/${enc(name)}`, { query: { upstream } }),
    datasets: (query: {
      upstream?: string;
      search?: string;
      author?: string;
      filter?: string;
      sort?: string;
      limit?: number;
      cursor?: string;
    }) => request<{ items: DiscoverItem[]; next_cursor: string | null }>("/api/hub/discover/datasets", { query }),
    dataset: (ns: string, name: string, upstream?: string) =>
      request<DiscoverDetail>(`/api/hub/discover/datasets/${enc(ns)}/${enc(name)}`, { query: { upstream } }),
  },
  imports: {
    list: () => request<ImportList>("/api/hub/imports"),
    get: (id: string) => request<ImportJob>(`/api/hub/imports/${enc(id)}`),
    cancel: (id: string) => request<ImportJob>(`/api/hub/imports/${enc(id)}/cancel`, { method: "POST" }),
    s3Preview: (body: S3ImportInput) =>
      request<S3Preview>("/api/hub/imports/s3/preview", { method: "POST", body }),
    hfPreview: (body: HfImportInput) =>
      request<HfPreview>("/api/hub/imports/hf/preview", { method: "POST", body }),
    startS3: (body: S3ImportInput) =>
      request<ImportJob>("/api/hub/imports/s3", { method: "POST", body }),
    startHf: (body: HfImportInput) =>
      request<ImportJob>("/api/hub/imports/hf", { method: "POST", body }),
  },
};

export type ImportJobState = "queued" | "running" | "completed" | "failed" | "cancelled";

export type ImportJob = {
  id: string;
  kind: "s3" | "huggingface";
  state: ImportJobState;
  phase?: string;
  url?: string;
  source?: Record<string, unknown>;
  repo_type: "model" | "dataset";
  namespace: string;
  name: string;
  revision?: string | null;
  total_files: number;
  completed_files: number;
  bytes_total: number;
  bytes_done: number;
  current_path?: string | null;
  error?: string | null;
  result?: { commit?: string; repo_url?: string; files?: number } | null;
  actor?: string;
  created: string;
  updated: string;
  started?: string | null;
  finished?: string | null;
};

export type S3ImportInput = {
  s3_url?: string;
  endpoint: string;
  bucket?: string;
  prefix?: string;
  region?: string;
  access_key_id?: string;
  secret_access_key?: string;
  repo_type?: "model" | "dataset";
  namespace?: string;
  name?: string;
  visibility?: string;
  description?: string;
  license?: string;
  task?: string;
  library?: string;
  tags?: string[];
};

export type S3Preview = {
  kind: "s3";
  s3_url: string;
  endpoint: string;
  bucket: string;
  prefix: string;
  region: string;
  total_files: number;
  total_bytes: number;
  files: { path: string; size: number; lfs: boolean }[];
  truncated: boolean;
  suggestions: { namespace: string | null; name: string | null; revision: string | null };
};

export type HfImportInput = {
  url: string;
  revision?: string;
  hf_token?: string;
  repo_type?: "model" | "dataset";
  namespace?: string;
  name?: string;
  visibility?: string;
  description?: string;
  license?: string;
  task?: string;
  library?: string;
  tags?: string[];
};

export type HfPreview = {
  kind: "huggingface";
  repo_type: "model" | "dataset";
  repo_id: string;
  namespace: string;
  name: string;
  revision: string;
  sha: string;
  description: string;
  license: string | null;
  task: string | null;
  library: string | null;
  tags: string[];
  private: boolean;
  gated: boolean | string;
  total_files: number;
  total_bytes: number;
  files: { path: string; size: number; lfs: boolean }[];
  truncated: boolean;
  source_url: string;
  suggestions: { namespace: string; name: string; revision: string };
};

export type ImportList = { items: ImportJob[]; next_cursor: string | null };
