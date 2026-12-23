import symbol from "./arsenal.svg";
export function Brand() {
  return (
    <span className="ar-brand">
      <img width="28" height="28" src={symbol} alt="" />
      Arsenal
    </span>
  );
}

/** The link to indentia.ai. The sign-in pages name the platform in full. */
export function Attribution({ platform = false }: { platform?: boolean }) {
  return (
    <a className="ar-credit" href="https://indentia.ai" target="_blank" rel="noreferrer">
      {platform ? "Part of Indentia Platform" : "Indentia"}
    </a>
  );
}
