/**
 * `/event/api/v1`: webhook subscriptions, their secrets, the test call and the
 * troubleshooting log (task 9.2). Shapes follow the public webhooks API; fields
 * the UI does not know are kept when a subscription is saved again.
 */
import { request } from "./http";

const V1 = "/event/api/v1";
const enc = encodeURIComponent;

export type WebhookHeader = { name: string; value: string };
/** A custom webhook secret; the server never returns the value. */
export type WebhookSecret = { name: string; value?: string };

export type WebhookCriteria = {
  anyLocal?: boolean;
  anyRemote?: boolean;
  anyFederated?: boolean;
  repoKeys?: string[];
  anyBuild?: boolean;
  selectedBuilds?: string[];
  anyReleaseBundle?: boolean;
  selectedReleaseBundles?: string[];
  includePatterns?: string[];
  excludePatterns?: string[];
  [extra: string]: unknown;
};

export type WebhookHandler = {
  /** `webhook` = predefined payload, `custom-webhook` = own method, headers and payload. */
  handler_type?: "webhook" | "custom-webhook" | string;
  url?: string;
  /** Predefined: shared secret (masked or absent on read). */
  secret?: string;
  use_secret_for_signing?: boolean;
  proxy?: string;
  custom_http_headers?: WebhookHeader[];
  /** Custom only. */
  method?: string;
  payload?: string;
  http_headers?: WebhookHeader[];
  secrets?: WebhookSecret[];
  [extra: string]: unknown;
};

export type WebhookSubscription = {
  key: string;
  description?: string;
  enabled?: boolean;
  /** Absent for a global webhook (assumed field name). */
  project_key?: string;
  event_filter?: { domain?: string; event_types?: string[]; criteria?: WebhookCriteria };
  handlers?: WebhookHandler[];
  [extra: string]: unknown;
};

/** Answer of the test call (assumed): HTTP status of the receiver and an optional message. */
export type WebhookTestResult = { success?: boolean; status_code?: number; message?: string; error?: string } | null | undefined;

export type WebhookMessage = {
  url?: string;
  method?: string;
  status_code?: number;
  headers?: Record<string, string> | WebhookHeader[];
  body?: string;
};

/** One delivery attempt of the troubleshooting log (assumed shape). */
export type WebhookDelivery = {
  id?: string;
  subscription_key?: string;
  project_key?: string;
  domain?: string;
  event_type?: string;
  /** `success` or `failure`. */
  status?: string;
  timestamp?: string | number;
  request?: WebhookMessage;
  response?: WebhookMessage;
  event?: unknown;
  error?: string;
};

const subscriptionList = (answer: WebhookSubscription[] | { subscriptions?: WebhookSubscription[] } | null | undefined) =>
  (Array.isArray(answer) ? answer : (answer?.subscriptions ?? [])).filter((s): s is WebhookSubscription => !!s && typeof s.key === "string" && s.key !== "");

const deliveryList = (answer: WebhookDelivery[] | { events?: WebhookDelivery[] } | null | undefined) =>
  (Array.isArray(answer) ? answer : (answer?.events ?? [])).filter((e): e is WebhookDelivery => !!e && typeof e === "object");

export const webhooks = {
  list: (signal?: AbortSignal) =>
    request<WebhookSubscription[] | { subscriptions?: WebhookSubscription[] }>(`${V1}/subscriptions`, { signal }).then(subscriptionList),
  get: (key: string, signal?: AbortSignal) => request<WebhookSubscription>(`${V1}/subscriptions/${enc(key)}`, { signal }),
  create: (body: WebhookSubscription) => request<unknown>(`${V1}/subscriptions`, { method: "POST", body, text: true }),
  update: (key: string, body: WebhookSubscription) => request<unknown>(`${V1}/subscriptions/${enc(key)}`, { method: "PUT", body, text: true }),
  remove: (key: string) => request<unknown>(`${V1}/subscriptions/${enc(key)}`, { method: "DELETE", text: true }),
  /** Replace one secret's value of an existing custom webhook (text/plain body). */
  setSecret: (key: string, name: string, value: string) =>
    request<unknown>(`${V1}/subscriptions/${enc(key)}/secrets/${enc(name)}`, {
      method: "PUT",
      body: value,
      headers: { "Content-Type": "text/plain" },
      text: true,
    }),
  /** Send a dummy payload with the given (unsaved) settings. */
  test: (body: WebhookSubscription) => request<WebhookTestResult>(`${V1}/subscriptions/test`, { method: "POST", body }),
  /** Delivery log, of one webhook with `key`. */
  troubleshooting: (key?: string, signal?: AbortSignal) =>
    request<WebhookDelivery[] | { events?: WebhookDelivery[] }>(`${V1}/troubleshooting`, { query: { subscription_key: key }, signal }).then(deliveryList),
};
