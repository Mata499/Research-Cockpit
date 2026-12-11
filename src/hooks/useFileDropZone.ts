import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from "react";
import { subscribeFileDrop } from "../lib/pdfDrop";

interface UseFileDropZoneOptions {
  enabled?: boolean;
  canActivate?: boolean;
  onDrop: (paths: string[]) => void;
  onError?: (message: string) => void;
}

export function useFileDropZone({
  enabled = true,
  canActivate = true,
  onDrop,
  onError,
}: UseFileDropZoneOptions): [boolean, Dispatch<SetStateAction<boolean>>] {
  const [dragActive, setDragActive] = useState(false);
  const canActivateRef = useRef(canActivate);
  const onDropRef = useRef(onDrop);
  const onErrorRef = useRef(onError);

  canActivateRef.current = canActivate;
  onDropRef.current = onDrop;
  onErrorRef.current = onError;

  useEffect(() => {
    if (!enabled) {
      setDragActive(false);
      return undefined;
    }
    let disposed = false;
    let stop: (() => void) | undefined;
    void subscribeFileDrop({
      onActiveChange: (active) => {
        if (!disposed && (!active || canActivateRef.current)) {
          setDragActive(active);
        }
      },
      onDrop: (paths) => {
        if (!disposed) {
          setDragActive(false);
          onDropRef.current(paths);
        }
      },
    })
      .then((unlisten) => {
        if (disposed) unlisten();
        else stop = unlisten;
      })
      .catch((cause) => {
        if (!disposed) {
          onErrorRef.current?.(
            `文件拖拽监听初始化失败：${cause instanceof Error ? cause.message : String(cause)}`,
          );
        }
      });

    return () => {
      disposed = true;
      stop?.();
      setDragActive(false);
    };
  }, [enabled]);

  return [dragActive, setDragActive];
}
