import { clsx, type ClassValue } from "clsx";

// Fluid Functionalism's `cn`, without tailwind-merge: the dashboard styles its own components in
// plain CSS and never passes conflicting utility classes, so joining is enough and saves ~20 KB.
export function cn(...inputs: ClassValue[]) {
  return clsx(inputs);
}
