import { Children, cloneElement, isValidElement, useId, type ReactNode, type ReactElement } from 'react';

type FieldElement = ReactElement<{
  id?: string;
  children?: ReactNode;
  'aria-describedby'?: string;
  'aria-invalid'?: boolean;
  'aria-required'?: boolean;
}>;

export function FormField({
  label,
  htmlFor,
  action,
  required = false,
  hint,
  error,
  className,
  children,
}: {
  label: ReactNode;
  htmlFor?: string;
  action?: ReactNode;
  required?: boolean;
  hint?: ReactNode;
  error?: ReactNode;
  className?: string;
  children?: ReactNode;
}) {
  const generatedId = useId();
  const controlId = htmlFor ?? `field-${generatedId}`;
  const hintId = `${controlId}-hint`;
  const errorId = `${controlId}-error`;
  let associated = false;
  function associate(nodes: ReactNode): ReactNode {
    return Children.map(nodes, (node) => {
      if (!isValidElement(node) || typeof node.type !== 'string') return node;
      const element = node as FieldElement;
      const isControl = ['input', 'select', 'textarea', 'button'].includes(node.type);
      if (isControl && (element.props.id === controlId || (!htmlFor && !associated))) {
        associated = true;
        return cloneElement(element, {
          id: controlId,
          'aria-describedby': [element.props['aria-describedby'], hint ? hintId : '', error ? errorId : ''].filter(Boolean).join(' ') || undefined,
          'aria-invalid': error ? true : element.props['aria-invalid'],
          'aria-required': required || undefined,
        });
      }
      return element.props.children ? cloneElement(element, { children: associate(element.props.children) }) : element;
    });
  }
  return (
    <div className={`form-field${className ? ` ${className}` : ''}`}>
      <div className="form-field-heading">
        <label htmlFor={controlId}>
          <span>
            {label}
            {required ? <span className="required-marker" aria-hidden="true">*</span> : null}
          </span>
        </label>
        {action}
      </div>
      {associate(children)}
      {hint ? <p id={hintId} className="form-field-hint">{hint}</p> : null}
      {error ? <p id={errorId} className="error-text" role="alert">{error}</p> : null}
    </div>
  );
}
