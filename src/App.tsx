import { Link, NavLink, Route, Routes, useLocation } from "react-router-dom";
import { useRef } from "react";
import { useGSAP } from "@gsap/react";
import gsap from "gsap";
import { StatusBar } from "@/components/StatusBar";
import { useRunEventsInvalidation } from "@/lib/useRunEvents";
import { useJobsChangedListener } from "@/lib/useJobsChanged";
import Kronbots from "./routes/Kronbots";
import KronbotDetail from "./routes/KronbotDetail";
import Home from "./routes/Home";
import Editor from "./routes/Editor";
import History from "./routes/History";
import RunDetail from "./routes/RunDetail";
import Settings from "./routes/Settings";
import AuditLog from "./routes/AuditLog";
import Owner from "./routes/Owner";
import kronloopWordmark from "./assets/kronloop-wordmark.png";

export default function App() {
  const { pathname } = useLocation();
  const mainRef = useRef<HTMLDivElement>(null);
  useRunEventsInvalidation();
  useJobsChangedListener();

  useGSAP(() => {
    gsap.fromTo(
      mainRef.current,
      { opacity: 0, y: 8 },
      { opacity: 1, y: 0, duration: 0.3, ease: "power2.out" }
    );
  }, { dependencies: [pathname], scope: mainRef });

  return (
    <div className="min-h-screen flex flex-col">
      <div className="flex-1 grid grid-cols-[240px_1fr]">
        <aside className="border-r bg-muted/30 p-6 flex flex-col gap-1">
          <Link to="/" className="mb-8 -mx-2 inline-block">
            <img
              src={kronloopWordmark}
              alt="Kronloop"
              className="h-24 w-auto select-none"
              draggable={false}
            />
          </Link>
          <NavItem to="/">Home</NavItem>
          <NavItem to="/editor/new">New job</NavItem>
          <NavItem to="/kronbots">Kronbots</NavItem>
          <NavItem to="/owner">Owner</NavItem>
          <NavItem to="/history">History</NavItem>
          <NavItem to="/settings">Settings</NavItem>
        </aside>
        <main ref={mainRef} className="p-10 overflow-auto">
          <Routes>
            <Route path="/" element={<Home />} />
            <Route path="/editor/:id" element={<Editor />} />
            <Route path="/kronbots" element={<Kronbots />} />
            <Route path="/kronbots/new" element={<Kronbots />} />
            <Route path="/kronbots/:id" element={<KronbotDetail />} />
            <Route path="/owner" element={<Owner />} />
            <Route path="/history" element={<History />} />
            <Route path="/runs/:id" element={<RunDetail />} />
            <Route path="/settings" element={<Settings />} />
            <Route path="/settings/audit-log" element={<AuditLog />} />
          </Routes>
        </main>
      </div>
      <StatusBar />
    </div>
  );
}

function NavItem({ to, children }: { to: string; children: React.ReactNode }) {
  return (
    <NavLink
      to={to}
      className={({ isActive }) =>
        `px-3 py-2 rounded-md text-sm transition-colors ${
          isActive ? "bg-primary text-primary-foreground" : "hover:bg-muted"
        }`
      }
    >
      {children}
    </NavLink>
  );
}
