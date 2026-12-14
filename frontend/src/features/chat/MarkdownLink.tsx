import { useState, type AnchorHTMLAttributes, type MouseEvent } from 'react';

import { apiAuthorizationHeaders } from '../../apiAuth';
import { useI18n } from '../../i18n';

type MarkdownLinkProps = AnchorHTMLAttributes<HTMLAnchorElement>;

const LOCAL_FILE_SCHEME = 'weiagent-file:';

export function MarkdownLink({ children, ...props }: MarkdownLinkProps) {
  const { t } = useI18n();
  const [failed, setFailed] = useState(false);
  const { href, onClick, ...linkProps } = props;
  if (href?.startsWith(LOCAL_FILE_SCHEME)) {
    const path = decodeLocalFilePath(href.slice(LOCAL_FILE_SCHEME.length));
    const name = path.split(/[\\/]/).pop()?.trim() || 'download';
    const handleClick = async (event: MouseEvent<HTMLAnchorElement>) => {
      event.preventDefault();
      onClick?.(event);
      try {
        const query = new URLSearchParams({ path });
        const response = await fetch(`/api/assets/file?${query.toString()}`, {
          credentials: 'same-origin',
          headers: apiAuthorizationHeaders(),
        });
        if (!response.ok) throw new Error(response.statusText);
        const objectUrl = URL.createObjectURL(await response.blob());
        const anchor = document.createElement('a');
        anchor.href = objectUrl;
        anchor.download = name;
        document.body.appendChild(anchor);
        anchor.click();
        anchor.remove();
        window.setTimeout(() => URL.revokeObjectURL(objectUrl), 60_000);
        setFailed(false);
      } catch {
        setFailed(true);
      }
    };
    return (
      <a
        {...linkProps}
        href={href}
        onClick={(event) => void handleClick(event)}
        data-download-failed={failed || undefined}
      >
        {children}{failed ? t('chat.downloadFailed') : ''}
      </a>
    );
  }
  return (
    <a {...linkProps} href={href} onClick={onClick} target="_blank" rel="noopener noreferrer">
      {children}
    </a>
  );
}

function decodeLocalFilePath(value: string): string {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}
