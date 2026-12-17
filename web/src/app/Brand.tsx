import symbol from "./arsenal.svg";
export function Brand() {
  return (
    <span className="ar-brand">
      <img width="28" height="28" src={symbol} alt="" />
      Arsenal
    </span>
  );
}

export function Attribution() {
  return (
    <a className="ar-credit" href="https://indentia.ai" target="_blank" rel="noreferrer">
      Indentia
    </a>
  );
}
