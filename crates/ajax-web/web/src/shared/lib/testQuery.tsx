import { type ReactElement, type ReactNode, useRef } from "react";
import { MantineProvider } from "@mantine/core";
import { QueryClientProvider } from "@tanstack/react-query";
import { render, renderHook, type RenderHookOptions, type RenderOptions } from "@testing-library/react-original";
import { createQueryClient } from "./queryClient";

function QueryTestProvider({ children }: { children: ReactNode }) {
  const clientRef = useRef(createQueryClient());
  return (
    <MantineProvider env="test" forceColorScheme="dark" withCssVariables={false} withGlobalClasses={false}>
      <QueryClientProvider client={clientRef.current}>{children}</QueryClientProvider>
    </MantineProvider>
  );
}

export function renderWithQuery(ui: ReactElement, options?: Omit<RenderOptions, "wrapper">) {
  return render(ui, { wrapper: QueryTestProvider, ...options });
}

export function renderHookWithQuery<Result, Props>(
  hook: (initialProps: Props) => Result,
  options?: Omit<RenderHookOptions<Props>, "wrapper">,
) {
  return renderHook(hook, { wrapper: QueryTestProvider, ...options });
}
