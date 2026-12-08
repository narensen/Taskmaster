import { Boxes, Globe, Puzzle, Server, Sparkles } from "lucide-react";

export interface StarterRecipe {
  id: string;
  title: string;
  subtitle: string;
  template: string;
  mode?: "auto" | "code" | "agent";
  prompt: string;
}

export const STARTER_RECIPES: StarterRecipe[] = [
  {
    id: "saas-next",
    title: "Next.js App",
    subtitle: "Multi-page App Router + typed API",
    template: "next",
    mode: "auto",
    prompt:
      "Build a modern SaaS workspace web app with clean navigation, searchable items, interactive detail drawer, and responsive dark/light layout.",
  },
  {
    id: "react-spa",
    title: "React + Vite SPA",
    subtitle: "Client-side state, filters & shortcuts",
    template: "vite-react",
    mode: "auto",
    prompt:
      "Build a fast React + TypeScript dashboard with instant search filtering, keyboard shortcuts, local persistence, and crisp empty states.",
  },
  {
    id: "landing-page",
    title: "Landing Page",
    subtitle: "Static HTML/CSS/JS launch site",
    template: "landing",
    mode: "auto",
    prompt:
      "Design a responsive product launch landing page with interactive feature switcher tabs, pricing comparison toggle, FAQ accordion, and dark/light theme.",
  },
  {
    id: "fastapi-service",
    title: "FastAPI Backend",
    subtitle: "Python REST service + pytest suite",
    template: "fastapi",
    mode: "auto",
    prompt:
      "Create a FastAPI service with Pydantic v2 schemas, clean SQLite/in-memory repository layer, validation errors, and full pytest integration tests.",
  },
  {
    id: "chrome-extension",
    title: "Browser Extension",
    subtitle: "Manifest V3 popup + active tab",
    template: "extension",
    mode: "agent",
    prompt:
      "Build a Manifest V3 browser extension with a clean monochrome popup UI, page metadata extractor, and chrome.storage persistence.",
  },
];

function recipeIcon(id: string) {
  if (id === "saas-next") return Sparkles;
  if (id === "react-spa") return Boxes;
  if (id === "landing-page") return Globe;
  if (id === "fastapi-service") return Server;
  return Puzzle;
}

export function StarterRecipes({
  activeTemplate,
  onPick,
}: {
  activeTemplate?: string;
  onPick: (recipe: StarterRecipe) => void;
}) {
  return (
    <section className="starter-recipes" aria-label="Starter recipes" data-testid="starter-recipes">
      <div className="starter-recipes-head">
        <span className="starter-recipes-label">Start from a recipe</span>
        <span className="muted small">Pre-loads stack files, contracts, and a clean prompt</span>
      </div>
      <div className="starter-recipes-grid">
        {STARTER_RECIPES.map((recipe) => {
          const Icon = recipeIcon(recipe.id);
          const picked = activeTemplate === recipe.template;
          return (
            <button
              key={recipe.id}
              type="button"
              className={`recipe-card ${picked ? "is-picked" : ""}`}
              data-testid={`recipe-${recipe.id}`}
              onClick={() => onPick(recipe)}
            >
              <span className="recipe-card-top">
                <Icon size={13} strokeWidth={1.8} aria-hidden />
                <span className="recipe-card-title">{recipe.title}</span>
              </span>
              <span className="recipe-card-sub">{recipe.subtitle}</span>
            </button>
          );
        })}
      </div>
    </section>
  );
}
