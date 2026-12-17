import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { LazyMotion, MotionConfig, domAnimation } from "motion/react";
import { App } from "@/App";
import { Router } from "@/router";
import "@/index.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    {/* Every animation honours the visitor's reduced-motion setting. */}
    {/* LazyMotion with the DOM animation features only keeps motion small (ADR 0035 cost). */}
    <LazyMotion features={domAnimation} strict>
      <MotionConfig reducedMotion="user">
        <Router>
          <App />
        </Router>
      </MotionConfig>
    </LazyMotion>
  </StrictMode>,
);
