import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Check, Minus, Plus, RotateCcw, X } from 'lucide-react';
import { useI18n } from '../i18n';

interface AvatarCropModalProps {
  file: File;
  title?: string;
  onCancel: () => void;
  onConfirm: (dataUrl: string) => void;
}

const STAGE_SIZE = 280;
const CROP_DIAMETER = 220;
const OUTPUT_SIZE = 160;

export const AvatarCropModal: React.FC<AvatarCropModalProps> = ({
  file,
  title,
  onCancel,
  onConfirm,
}) => {
  const { locale, t } = useI18n();
  const [imgUrl, setImgUrl] = useState<string | null>(null);
  const [naturalSize, setNaturalSize] = useState<{ w: number; h: number } | null>(null);
  const [zoom, setZoom] = useState(1);
  const [offset, setOffset] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [dragging, setDragging] = useState(false);
  const [saving, setSaving] = useState(false);

  const imgElRef = useRef<HTMLImageElement | null>(null);
  const dragStartRef = useRef<{ x: number; y: number; origX: number; origY: number } | null>(null);

  useEffect(() => {
    const url = URL.createObjectURL(file);
    setImgUrl(url);
    return () => {
      URL.revokeObjectURL(url);
    };
  }, [file]);

  const baseScale = useMemo(() => {
    if (!naturalSize) return 1;
    const minSide = Math.min(naturalSize.w, naturalSize.h);
    return minSide > 0 ? CROP_DIAMETER / minSide : 1;
  }, [naturalSize]);

  const clampOffset = useCallback(
    (x: number, y: number, z: number) => {
      if (!naturalSize) return { x: 0, y: 0 };
      const renderedW = naturalSize.w * baseScale * z;
      const renderedH = naturalSize.h * baseScale * z;
      const maxX = Math.max(0, (renderedW - CROP_DIAMETER) / 2);
      const maxY = Math.max(0, (renderedH - CROP_DIAMETER) / 2);
      return {
        x: Math.max(-maxX, Math.min(maxX, x)),
        y: Math.max(-maxY, Math.min(maxY, y)),
      };
    },
    [baseScale, naturalSize],
  );

  const handleZoomChange = (nextZoom: number) => {
    const clampedZ = Math.max(1, Math.min(3, nextZoom));
    setZoom(clampedZ);
    setOffset((prev) => clampOffset(prev.x, prev.y, clampedZ));
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.currentTarget.setPointerCapture(e.pointerId);
    setDragging(true);
    dragStartRef.current = {
      x: e.clientX,
      y: e.clientY,
      origX: offset.x,
      origY: offset.y,
    };
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!dragging || !dragStartRef.current) return;
    const dx = e.clientX - dragStartRef.current.x;
    const dy = e.clientY - dragStartRef.current.y;
    setOffset(clampOffset(dragStartRef.current.origX + dx, dragStartRef.current.origY + dy, zoom));
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!dragging) return;
    setDragging(false);
    dragStartRef.current = null;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      // ignore
    }
  };

  const handleWheel = (e: React.WheelEvent<HTMLDivElement>) => {
    e.preventDefault();
    const delta = e.deltaY < 0 ? 0.1 : -0.1;
    handleZoomChange(Number((zoom + delta).toFixed(2)));
  };

  const handleApply = () => {
    const img = imgElRef.current;
    if (!img || !naturalSize || saving) return;
    setSaving(true);
    try {
      const totalScale = baseScale * zoom;
      // Circle center in stage is (STAGE_SIZE/2, STAGE_SIZE/2); image center is shifted by `offset`.
      const srcSide = CROP_DIAMETER / totalScale;
      const sx = naturalSize.w / 2 - (CROP_DIAMETER / 2 + offset.x) / totalScale;
      const sy = naturalSize.h / 2 - (CROP_DIAMETER / 2 + offset.y) / totalScale;

      const canvas = document.createElement('canvas');
      canvas.width = OUTPUT_SIZE;
      canvas.height = OUTPUT_SIZE;
      const ctx = canvas.getContext('2d');
      if (!ctx) return;

      ctx.imageSmoothingEnabled = true;
      ctx.imageSmoothingQuality = 'high';
      ctx.drawImage(
        img,
        Math.max(0, Math.min(naturalSize.w - srcSide, sx)),
        Math.max(0, Math.min(naturalSize.h - srcSide, sy)),
        srcSide,
        srcSide,
        0,
        0,
        OUTPUT_SIZE,
        OUTPUT_SIZE,
      );

      let result = '';
      const qualities = [0.86, 0.72, 0.58, 0.44];
      for (const q of qualities) {
        const webp = canvas.toDataURL('image/webp', q);
        if (webp.startsWith('data:image/webp') && webp.length <= 22_000) {
          result = webp;
          break;
        }
        const jpeg = canvas.toDataURL('image/jpeg', q);
        if (jpeg.length <= 22_000) {
          result = jpeg;
          break;
        }
      }
      if (!result) result = canvas.toDataURL('image/jpeg', 0.36);
      onConfirm(result);
    } finally {
      setSaving(false);
    }
  };

  const renderedW = naturalSize ? naturalSize.w * baseScale * zoom : CROP_DIAMETER;
  const renderedH = naturalSize ? naturalSize.h * baseScale * zoom : CROP_DIAMETER;

  return (
    <div
      className="modal-backdrop"
      style={{ zIndex: 140 }}
      onClick={onCancel}
    >
      <div
        className="modal-card"
        style={{ maxWidth: 380 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <h2 className="modal-title">
            {title ?? (locale === 'en' ? 'Adjust Avatar' : 'Настройка аватара')}
          </h2>
          <button type="button" className="icon-btn" onClick={onCancel} aria-label={t('close')}>
            <X size={16} />
          </button>
        </div>

        <p style={{ margin: '0 0 14px', fontSize: 12, color: 'var(--text-muted)' }}>
          {locale === 'en'
            ? 'Drag to center and scroll or use the slider to zoom inside the circle.'
            : 'Перетащите фото и настройте масштаб, чтобы точно вписать его в круг.'}
        </p>

        <div
          className={`avatar-crop-stage ${dragging ? 'dragging' : ''}`}
          style={{ width: STAGE_SIZE, height: STAGE_SIZE }}
          onPointerDown={handlePointerDown}
          onPointerMove={handlePointerMove}
          onPointerUp={handlePointerUp}
          onWheel={handleWheel}
        >
          {imgUrl && (
            <img
              ref={imgElRef}
              src={imgUrl}
              alt="Avatar preview"
              draggable={false}
              className="avatar-crop-img"
              onLoad={(e) => {
                const el = e.currentTarget;
                setNaturalSize({ w: el.naturalWidth, h: el.naturalHeight });
                setZoom(1);
                setOffset({ x: 0, y: 0 });
              }}
              style={{
                width: renderedW,
                height: renderedH,
                transform: `translate(-50%, -50%) translate(${offset.x}px, ${offset.y}px)`,
              }}
            />
          )}
          <div
            className="avatar-crop-circle-mask"
            style={{ width: CROP_DIAMETER, height: CROP_DIAMETER }}
            aria-hidden="true"
          />
        </div>

        <div className="avatar-crop-zoom-row">
          <button
            type="button"
            className="icon-btn"
            style={{ width: 28, height: 28 }}
            onClick={() => handleZoomChange(zoom - 0.15)}
          >
            <Minus size={13} />
          </button>
          <input
            type="range"
            min={1}
            max={3}
            step={0.02}
            value={zoom}
            onChange={(e) => handleZoomChange(Number(e.target.value))}
            className="rune-slider"
            style={{ flex: 1 }}
          />
          <button
            type="button"
            className="icon-btn"
            style={{ width: 28, height: 28 }}
            onClick={() => handleZoomChange(zoom + 0.15)}
          >
            <Plus size={13} />
          </button>
          <button
            type="button"
            className="icon-btn"
            style={{ width: 28, height: 28 }}
            onClick={() => {
              setZoom(1);
              setOffset({ x: 0, y: 0 });
            }}
            title={locale === 'en' ? 'Reset' : 'Сбросить'}
          >
            <RotateCcw size={13} />
          </button>
        </div>

        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8, marginTop: 18 }}>
          <button type="button" className="btn-ghost" onClick={onCancel}>
            {t('cancel')}
          </button>
          <button
            type="button"
            className="btn-primary"
            disabled={!naturalSize || saving}
            onClick={handleApply}
          >
            <Check size={14} />
            <span>{locale === 'en' ? 'Apply' : 'Применить'}</span>
          </button>
        </div>
      </div>
    </div>
  );
};
