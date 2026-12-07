import { useQuery } from "@tanstack/react-query";
import { fetchHealthStatus } from "@/shared/lib/api";
import { queryKeys } from "@/shared/lib/queryClient";

export function useHealthQuery() {
  return useQuery({
    queryKey: queryKeys.health(),
    queryFn: fetchHealthStatus,
    refetchInterval: 60_000,
  });
}