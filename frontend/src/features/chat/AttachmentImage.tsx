import { useMemo, useState, type ImgHTMLAttributes } from 'react';

import type { ImageAttachment } from '../../types';
import { useObjectUrl } from '../../hooks/useObjectUrl';
import {
  ATTACHMENT_DISPLAY_EDGE,
  attachmentImageUrl,
  isProtectedImage,
  type AttachmentImageVariant,
} from './imageAttachments';

type AttachmentImageProps = Omit<ImgHTMLAttributes<HTMLImageElement>, 'src'> & {
  attachment: ImageAttachment;
  variant?: AttachmentImageVariant;
};

export function AttachmentImage({
  attachment,
  variant = 'display',
  decoding = 'async',
  onError,
  ...props
}: AttachmentImageProps) {
  const maxEdge = variant === 'original' ? undefined : ATTACHMENT_DISPLAY_EDGE;
  const source = useMemo(
    () => attachmentImageUrl(attachment, { max_edge: maxEdge }),
    [attachment, maxEdge],
  );
  const protectedImage = isProtectedImage(attachment);
  const result = useObjectUrl(source, protectedImage);
  const displaySource = protectedImage ? result.url : source;
  const [failedSource, setFailedSource] = useState('');
  const failed = result.failed || failedSource === source;

  if (!displaySource || failed) return null;
  return (
    <img
      {...props}
      src={displaySource}
      alt={props.alt ?? ''}
      decoding={decoding}
      referrerPolicy="no-referrer"
      onError={(event) => {
        setFailedSource(source);
        onError?.(event);
      }}
    />
  );
}
