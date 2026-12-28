import { DocsLayout } from "@/components/geistdocs/docs-layout";
import { getRootLang } from "@/lib/geistdocs/root-params";
import { source } from "@/lib/geistdocs/source";

const structuredData = {
  "@context": "https://schema.org",
  "@type": "SoftwareApplication",
  name: "agent-desktop",
  applicationCategory: "DeveloperApplication",
  applicationSubCategory: "Desktop automation",
  operatingSystem: "macOS 13+, Windows 10 1809+, Ubuntu 24.04+",
  description:
    "A CLI and C library that lets AI agents read and operate desktop apps on macOS, Windows, and Linux through the OS accessibility tree.",
  url: "https://agent-browser.dev/desktop",
  codeRepository: "https://github.com/vercel-labs/agent-desktop",
  license: "https://www.apache.org/licenses/LICENSE-2.0",
  isAccessibleForFree: true,
  offers: { "@type": "Offer", price: "0", priceCurrency: "USD" },
  publisher: { "@type": "Organization", name: "Vercel", url: "https://vercel.com" },
  sameAs: ["https://www.npmjs.com/package/agent-desktop", "https://github.com/vercel-labs/agent-desktop"],
};

const Layout = async ({ children }: LayoutProps<"/[lang]/desktop">) => {
  const lang = await getRootLang();

  return (
    <div className="bg-background-200">
      <script
        type="application/ld+json"
        dangerouslySetInnerHTML={{ __html: JSON.stringify(structuredData) }}
      />
      <DocsLayout tree={source.pageTree[lang]}>{children}</DocsLayout>
    </div>
  );
};

export default Layout;
