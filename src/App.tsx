import { Link, NavLink, Route, Routes } from "react-router-dom";
import Home from "./routes/Home";
import Editor from "./routes/Editor";
import History from "./routes/History";
import RunDetail from "./routes/RunDetail";
import Settings from "./routes/Settings";

export default function App() {
  return (
    <div className="min-h-screen grid grid-cols-[240px_1fr]">
      <aside className="border-r bg-muted/30 p-6 flex flex-col gap-1">
        <Link to="/" className="font-serif text-3xl mb-8">Relay</Link>
        <NavItem to="/">Home</NavItem>
        <NavItem to="/editor/new">New job</NavItem>
        <NavItem to="/history">History</NavItem>
        <NavItem to="/settings">Settings</NavItem>
      </aside>
      <main className="p-10 overflow-auto">
        <Routes>
          <Route path="/" element={<Home />} />
          <Route path="/editor/:id" element={<Editor />} />
          <Route path="/history" element={<History />} />
          <Route path="/runs/:id" element={<RunDetail />} />
          <Route path="/settings" element={<Settings />} />
        </Routes>
      </main>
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
