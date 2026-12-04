import { useMemo, useState, type ImgHTMLAttributes } from 'react';

import type { ImageAttachment } from '../../types';
import { useObjectUrl } from '../../hooks/useObjectUrl';
import { attachmentImageUrl } from './imageAttachments';

type AttachmentImageProps = Omit<ImgHTMLAttributes<HTMLImageElement>, 'src'> & {
  attachment: ImageAttachment;
};

export function AttachmentImage({ attachment, onError, ...props }: AttachmentImageProps) {
  const source = useMemo(() => attachmentImageUrl(attachment), [attachment]);
  const result = useObjectUrl(source, attachment.source_type === 'local');
  const displaySource = attachment.source_type === 'local' ? result.url : source;
  const [failedSource, setFailedSource] = useState('');
  const failed = result.failed || failedSource === source;

  if (!displaySource || failed) return null;
  return (
    <img
      {...props}
      src={displaySource}
      alt={props.alt ?? ''}
      referrerPolicy="no-referrer"
      onError={(event) => {
        setFailedSource(source);
        onError?.(event);
      }}
    />
  );
}
