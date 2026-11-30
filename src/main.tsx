import ReactDOM from "react-dom/client";

import "@fontsource-variable/montserrat";
import "./styles/tokens.css";
import "./styles/global.css";

import App from "./App";

const rootElement = document.getElementById("root");
if (!rootElement) throw new Error("Missing #root element");

ReactDOM.createRoot(rootElement).render(<App />);
