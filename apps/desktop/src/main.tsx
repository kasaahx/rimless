import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import ClipboardPopup from "./components/ClipboardPopup";
import ClipboardPreview from "./components/ClipboardPreview";
import "./index.css";

const view = new URLSearchParams(window.location.search).get("view");

function renderView() {
  if (view === "clipboard-popup") return <ClipboardPopup />;
  if (view === "clipboard-preview") return <ClipboardPreview />;
  return <App />;
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>{renderView()}</React.StrictMode>
);
