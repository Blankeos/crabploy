import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { LazyMotion, MotionConfig, domAnimation } from "motion/react";
import { setNonce } from "get-nonce";
import { App } from "@/App";
import { Router } from "@/router";
import "@/index.css";

// The page's CSP allows inserted <style> elements only by hash or by this page load's nonce,
// which the daemon writes into <meta name="csp-nonce"> (ADR 0035). The sheet's scroll lock reads
// it through get-nonce; motion through MotionConfig.
const nonce = document.querySelector<HTMLMetaElement>('meta[name="csp-nonce"]')?.content;
const cspNonce = nonce && nonce !== "__CSP_NONCE__" ? nonce : undefined;
if (cspNonce) setNonce(cspNonce);

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    {/* Every animation honours the visitor's reduced-motion setting. */}
    {/* LazyMotion with the DOM animation features only keeps motion small (ADR 0035 cost). */}
    <LazyMotion features={domAnimation} strict>
      <MotionConfig reducedMotion="user" nonce={cspNonce}>
        <Router>
          <App />
        </Router>
      </MotionConfig>
    </LazyMotion>
  </StrictMode>,
);
